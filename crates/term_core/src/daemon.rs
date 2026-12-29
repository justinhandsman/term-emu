//! Per-user decoupled session daemon server, client, macOS/Unix `SCM_RIGHTS`
//! FD handoff for zero-downtime in-place upgrades, and macOS LaunchAgent helper.

use crate::agent::{decode_base64_bytes, encode_base64};
use crate::daemon_protocol::{
    DaemonPaneMeta, DaemonRequest, DaemonResponse, HibernationSnapshot, ReplayRing,
    paginate_scrollback_slice, read_frame, read_hibernation_history_page,
    read_hibernation_snapshot, try_read_frame, write_frame, write_hibernation_snapshot,
};
use crate::osc::{OscEvent, OscScanner};
use crate::split_tree::PaneId;
use crate::terminal::now_unix_ms;
use crate::updater::CURRENT_VERSION;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Osc52, Term};
use alacritty_terminal::vte::ansi::Processor;
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

/// Maximum file descriptors transferred in a single `SCM_RIGHTS` `sendmsg` batch.
pub const MAX_HANDOFF_FDS: usize = 16;

/// Default seconds an empty daemon (0 panes, 0 connected clients) waits before exiting.
pub const IDLE_EXIT_SECS: u64 = 10;

/// Fast client socket connect timeout.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(150);

/// Maximum time `ensure_daemon_running` waits for a freshly spawned daemon to come online.
pub const ENSURE_DAEMON_WAIT_TIMEOUT: Duration = Duration::from_secs(1);

/// macOS LaunchAgent label for the per-user session daemon.
pub const MACOS_LAUNCH_AGENT_LABEL: &str = "com.termemu.session-daemon";

/// Maximum queued outbound responses/deltas per attached client before dropping excess deltas.
const CLIENT_OUTBOUND_QUEUE_CAP: usize = 256;

// ============================================================================
// Standard Paths
// ============================================================================

/// Returns the default per-user session daemon Unix socket path:
/// - macOS: `~/Library/Application Support/term-emu/daemon.sock`
/// - Linux/other Unix: `$XDG_RUNTIME_DIR/term-emu/daemon.sock` (falling back to data dir)
pub fn default_daemon_socket_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::data_dir().map(|base| base.join("term-emu").join("daemon.sock"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg).join("term-emu").join("daemon.sock"));
        }
        dirs::runtime_dir()
            .or_else(dirs::data_dir)
            .map(|base| base.join("term-emu").join("daemon.sock"))
    }
}

/// Returns the default hibernation snapshot directory:
/// `~/Library/Application Support/term-emu/hibernated/` on macOS.
pub fn default_hibernation_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("term-emu").join("hibernated"))
}

/// Returns the per-user macOS LaunchAgent plist path:
/// `~/Library/LaunchAgents/com.termemu.session-daemon.plist`.
pub fn macos_launch_agent_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| {
        home.join("Library")
            .join("LaunchAgents")
            .join(format!("{MACOS_LAUNCH_AGENT_LABEL}.plist"))
    })
}

/// Formats a `com.termemu.session-daemon` macOS LaunchAgent plist for launching
/// the per-user session daemon on demand (`KeepAlive: false`, `RunAtLoad: false`,
/// `ProcessType: Interactive`).
pub fn format_macos_launch_agent_plist(binary_path: &Path, socket_path: &Path) -> String {
    let bin_escaped = xml_escape(&binary_path.to_string_lossy());
    let sock_escaped = xml_escape(&socket_path.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{MACOS_LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{bin_escaped}</string>
        <string>daemon</string>
        <string>--socket</string>
        <string>{sock_escaped}</string>
    </array>
    <key>KeepAlive</key>
    <false/>
    <key>RunAtLoad</key>
    <false/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    )
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

// ============================================================================
// macOS / Unix `SCM_RIGHTS` File Descriptor Passing
// ============================================================================

/// Sends up to `MAX_HANDOFF_FDS` (16) raw OS file descriptors alongside a 1-byte
/// metadata tag across a Unix domain socket using `sendmsg` + `SCM_RIGHTS`.
pub fn send_fds_over_unix_socket(
    stream: &UnixStream,
    payload_byte: u8,
    fds: &[RawFd],
) -> Result<()> {
    if fds.len() > MAX_HANDOFF_FDS {
        bail!(
            "cannot send {} FDs in one SCM_RIGHTS batch (max {})",
            fds.len(),
            MAX_HANDOFF_FDS
        );
    }

    let mut data_byte = [payload_byte; 1];
    let mut iov = libc::iovec {
        iov_base: data_byte.as_mut_ptr().cast::<libc::c_void>(),
        iov_len: data_byte.len(),
    };

    // SAFETY: `msghdr` is a C POD struct where all-zero initialization is valid.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;

    let fds_byte_len = std::mem::size_of_val(fds);
    // Backing buffer aligned to `usize` (>= `align_of::<libc::cmsghdr>()` on all Unix targets).
    let mut cmsg_buf: Vec<usize> = Vec::new();

    if !fds.is_empty() {
        // SAFETY: `CMSG_SPACE` is a pure size calculation over the FD payload length,
        // which is bounded by `MAX_HANDOFF_FDS * size_of::<RawFd>() <= 64` bytes.
        let space = unsafe { libc::CMSG_SPACE(fds_byte_len as libc::c_uint) as usize };
        let words = space.div_ceil(std::mem::size_of::<usize>());
        cmsg_buf.resize(words, 0);

        msg.msg_control = cmsg_buf.as_mut_ptr().cast::<libc::c_void>();
        msg.msg_controllen = space as _;

        // SAFETY: `msg.msg_control` points to a zeroed, `usize`-aligned buffer of `space`
        // bytes (`>= CMSG_SPACE(fds_byte_len)`), so `CMSG_FIRSTHDR` returns a valid non-null
        // aligned `*mut libc::cmsghdr` and `CMSG_DATA` points to at least `fds_byte_len`
        // writable bytes inside `cmsg_buf`.
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            if cmsg.is_null() {
                bail!("CMSG_FIRSTHDR returned null while constructing SCM_RIGHTS message");
            }
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(fds_byte_len as libc::c_uint) as _;

            let data_ptr = libc::CMSG_DATA(cmsg);
            std::ptr::copy_nonoverlapping(fds.as_ptr().cast::<u8>(), data_ptr, fds_byte_len);
        }
    }

    let sock_fd = stream.as_raw_fd();
    loop {
        // SAFETY: `sock_fd` is a valid open UnixStream FD, `msg` references live stack
        // `iov` (`data_byte`) and live `cmsg_buf` for the duration of the syscall.
        let sent = unsafe { libc::sendmsg(sock_fd, &msg, 0) };
        if sent < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err).context("sendmsg(SCM_RIGHTS) failed");
        }
        if sent == 0 {
            bail!("sendmsg(SCM_RIGHTS) sent 0 bytes");
        }
        return Ok(());
    }
}

/// Receives a 1-byte metadata tag and up to `MAX_HANDOFF_FDS` (16) OS file descriptors
/// transferred via `SCM_RIGHTS` over a Unix domain socket.
///
/// Every received descriptor is immediately marked `FD_CLOEXEC` and wrapped in `OwnedFd`
/// so descriptors cannot leak on error or across child `exec`.
pub fn recv_fds_over_unix_socket(stream: &UnixStream) -> Result<(u8, Vec<OwnedFd>)> {
    let mut data_byte = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: data_byte.as_mut_ptr().cast::<libc::c_void>(),
        iov_len: data_byte.len(),
    };

    let max_fds_bytes = MAX_HANDOFF_FDS * std::mem::size_of::<RawFd>();
    // SAFETY: `CMSG_SPACE` is a pure size computation for up to `MAX_HANDOFF_FDS` descriptors.
    let space = unsafe { libc::CMSG_SPACE(max_fds_bytes as libc::c_uint) as usize };
    let words = space.div_ceil(std::mem::size_of::<usize>());
    let mut cmsg_buf = vec![0usize; words];

    // SAFETY: `msghdr` is a C POD struct where zero initialization is valid.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast::<libc::c_void>();
    msg.msg_controllen = space as _;

    let sock_fd = stream.as_raw_fd();
    let recvd = loop {
        // SAFETY: `sock_fd` is a live UnixStream FD, and `msg` points to live `iov` and
        // `usize`-aligned `cmsg_buf` sized to `space` bytes for the duration of `recvmsg`.
        let n = unsafe { libc::recvmsg(sock_fd, &mut msg, 0) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err).context("recvmsg(SCM_RIGHTS) failed");
        }
        break n;
    };

    if recvd == 0 {
        bail!("recvmsg(SCM_RIGHTS) hit EOF before receiving metadata byte");
    }

    let mut received_fds = Vec::new();

    // SAFETY: `recvmsg` populated `msg.msg_control` / `msg.msg_controllen` inside `cmsg_buf`.
    // `CMSG_FIRSTHDR` and `CMSG_NXTHDR` walk valid headers within `msg_controllen`.
    // Each `RawFd` extracted from an `SCM_RIGHTS` payload is a brand-new FD owned by this
    // process, so setting `FD_CLOEXEC` and wrapping with `OwnedFd::from_raw_fd` transfers
    // unique ownership cleanly.
    unsafe {
        let header_overhead = libc::CMSG_LEN(0) as usize;
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let cmsg_len = (*cmsg).cmsg_len as usize;
                let data_len = cmsg_len.saturating_sub(header_overhead);
                let fd_count = data_len / std::mem::size_of::<RawFd>();
                let data_ptr = libc::CMSG_DATA(cmsg);
                for idx in 0..fd_count {
                    let mut raw_fd: RawFd = -1;
                    let src = data_ptr.add(idx * std::mem::size_of::<RawFd>());
                    std::ptr::copy_nonoverlapping(
                        src,
                        (&mut raw_fd as *mut RawFd).cast::<u8>(),
                        std::mem::size_of::<RawFd>(),
                    );
                    if raw_fd >= 0 {
                        let _ = libc::fcntl(raw_fd, libc::F_SETFD, libc::FD_CLOEXEC);
                        received_fds.push(OwnedFd::from_raw_fd(raw_fd));
                    }
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }

    if (msg.msg_flags & libc::MSG_CTRUNC) != 0 {
        bail!("recvmsg(SCM_RIGHTS) control data was truncated (MSG_CTRUNC)");
    }

    Ok((data_byte[0], received_fds))
}

// ============================================================================
// Zero-Downtime Upgrade Handoff Manifest
// ============================================================================

/// Serialized pane state sent to a successor daemon during `PrepareUpgrade`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradePaneRecord {
    pub meta: DaemonPaneMeta,
    pub has_pty_fd: bool,
    pub screen_text: String,
    #[serde(default)]
    pub hibernation_snapshot_path: Option<PathBuf>,
}

/// Top-level manifest transmitted ahead of `SCM_RIGHTS` FD batches during in-place upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeManifest {
    pub version: String,
    pub source_pid: u32,
    pub panes: Vec<UpgradePaneRecord>,
    pub expected_fd_count: usize,
}

/// Result received by a successor daemon accepting an upgrade handoff stream.
#[derive(Debug)]
pub struct UpgradeHandoff {
    pub manifest: UpgradeManifest,
    pub pty_master_fds: Vec<OwnedFd>,
}

/// Receives an upgrade manifest plus all batched `SCM_RIGHTS` PTY master FDs from
/// a predecessor daemon, then sends `DaemonResponse::Ok` acknowledgement.
pub fn receive_upgrade_handoff(stream: &mut UnixStream) -> Result<UpgradeHandoff> {
    let manifest: UpgradeManifest =
        read_frame(stream).context("failed to read upgrade handoff manifest")?;
    let mut fds = Vec::with_capacity(manifest.expected_fd_count);
    let mut expected_batch: u8 = 0;

    while fds.len() < manifest.expected_fd_count {
        let (batch_tag, mut batch_fds) =
            recv_fds_over_unix_socket(stream).context("failed to receive SCM_RIGHTS FD batch")?;
        if batch_tag != expected_batch {
            bail!(
                "upgrade handoff FD batch out of sequence: expected {expected_batch}, got {batch_tag}"
            );
        }
        if batch_fds.is_empty() {
            bail!("upgrade handoff received empty FD batch");
        }
        fds.append(&mut batch_fds);
        expected_batch = expected_batch.wrapping_add(1);
    }

    if fds.len() != manifest.expected_fd_count {
        bail!(
            "upgrade handoff FD count mismatch: expected {}, received {}",
            manifest.expected_fd_count,
            fds.len()
        );
    }

    write_frame(stream, &DaemonResponse::Ok)?;
    Ok(UpgradeHandoff {
        manifest,
        pty_master_fds: fds,
    })
}

// ============================================================================
// Headless / Live Terminal State Helpers
// ============================================================================

struct DaemonTermDims {
    cols: usize,
    rows: usize,
}

impl Dimensions for DaemonTermDims {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone, Default)]
struct DaemonTermEvents {
    title: Arc<Mutex<Option<String>>>,
}

impl EventListener for DaemonTermEvents {
    fn send_event(&self, event: Event) {
        match event {
            Event::Title(t) => *self.title.lock() = Some(t),
            Event::ResetTitle => *self.title.lock() = None,
            _ => {}
        }
    }
}

struct LivePaneState {
    term: Term<DaemonTermEvents>,
    processor: Processor,
    osc_scanner: OscScanner,
    title_slot: Arc<Mutex<Option<String>>>,
    pty_master: Option<Box<dyn MasterPty + Send>>,
    pty_writer: Option<Box<dyn Write + Send>>,
    child: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>>,
    /// Set to `true` after `PrepareUpgrade` transfers the PTY FD to a successor so
    /// dropping the predecessor pane does NOT terminate the child shell.
    handed_off: bool,
    /// Recorded input bytes when operating in headless test mode (no real PTY).
    headless_input_log: Vec<u8>,
}

impl LivePaneState {
    fn new_headless(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let title_slot = Arc::new(Mutex::new(None));
        let events = DaemonTermEvents {
            title: Arc::clone(&title_slot),
        };
        let config = TermConfig {
            scrolling_history: scrollback_lines,
            osc52: Osc52::Disabled,
            ..TermConfig::default()
        };
        let dims = DaemonTermDims {
            cols: cols as usize,
            rows: rows as usize,
        };
        Self {
            term: Term::new(config, &dims, events),
            processor: Processor::new(),
            osc_scanner: OscScanner::new(),
            title_slot,
            pty_master: None,
            pty_writer: None,
            child: Arc::new(Mutex::new(None)),
            handed_off: false,
            headless_input_log: Vec::new(),
        }
    }

    fn advance_bytes(&mut self, bytes: &[u8]) -> Option<PathBuf> {
        let mut new_cwd = None;
        for ev in self.osc_scanner.advance(bytes) {
            if let OscEvent::CwdChanged(path) = ev {
                new_cwd = Some(path);
            }
        }
        self.processor.advance(&mut self.term, bytes);
        new_cwd
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let dims = DaemonTermDims {
            cols: cols as usize,
            rows: rows as usize,
        };
        self.term.resize(dims);
        if let Some(master) = &self.pty_master {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    fn extract_screen_text(&self) -> String {
        let grid = self.term.grid();
        let rows = grid.screen_lines();
        let cols = grid.columns();
        let mut lines = Vec::with_capacity(rows);
        for row_idx in 0..rows {
            lines.push(extract_grid_line(grid, Line(row_idx as i32), cols));
        }
        lines.join("\n")
    }

    fn extract_scrollback_lines(&self) -> Vec<String> {
        let grid = self.term.grid();
        let history = grid.history_size() as i32;
        let cols = grid.columns();
        let mut out = Vec::with_capacity(history as usize);
        for line_idx in (-history)..0 {
            out.push(extract_grid_line(grid, Line(line_idx), cols));
        }
        out
    }

    fn hydrate_from_snapshot(&mut self, snap: &HibernationSnapshot) {
        // Feed scrollback lines followed by the exact screen lines so scrollback lands
        // back in the history buffer and the screen matches the pre-hibernation viewport.
        let mut stream = String::new();
        for line in &snap.scrollback_lines {
            stream.push_str(line);
            stream.push_str("\r\n");
        }
        let screen_lines: Vec<&str> = snap.screen_text.split('\n').collect();
        for (idx, line) in screen_lines.iter().enumerate() {
            stream.push_str(line);
            if idx + 1 < screen_lines.len() {
                stream.push_str("\r\n");
            }
        }
        if !stream.is_empty() {
            self.processor.advance(&mut self.term, stream.as_bytes());
        }
        if let Some(title) = &snap.title {
            *self.title_slot.lock() = Some(title.clone());
        }
    }

    fn master_raw_fd(&self) -> Option<RawFd> {
        self.pty_master.as_ref().and_then(|m| m.as_raw_fd())
    }

    fn kill_child_if_owned(&mut self) {
        if !self.handed_off
            && let Some(mut child) = self.child.lock().take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for LivePaneState {
    fn drop(&mut self) {
        self.kill_child_if_owned();
    }
}

fn extract_grid_line(
    grid: &alacritty_terminal::grid::Grid<alacritty_terminal::term::cell::Cell>,
    line: Line,
    cols: usize,
) -> String {
    let row = &grid[line];
    let mut text = String::with_capacity(cols);
    for col in 0..cols {
        let cell = &row[Column(col)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        text.push(cell.c);
    }
    text.trim_end_matches(' ').to_string()
}

fn screen_text_to_snapshot_bytes(screen_text: &str) -> Vec<u8> {
    screen_text.replace('\n', "\r\n").into_bytes()
}

// ============================================================================
// Managed Pane & Session Daemon State
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientId(pub u64);

struct ClientSubscriber {
    client_id: ClientId,
    tx: SyncSender<DaemonResponse>,
}

enum PaneLifecycle {
    Live(Box<LivePaneState>),
    Hibernated {
        snapshot_path: PathBuf,
        screen_preview: String,
    },
}

struct ManagedPane {
    meta: DaemonPaneMeta,
    replay: ReplayRing,
    lifecycle: PaneLifecycle,
    subscribers: Vec<ClientSubscriber>,
}

impl ManagedPane {
    fn sync_meta_counts(&mut self) {
        self.meta.attached_clients = self.subscribers.len();
        self.meta.seq = self.replay.latest_seq();
        if let PaneLifecycle::Live(live) = &self.lifecycle
            && let Some(title) = live.title_slot.lock().clone()
        {
            self.meta.title = Some(title);
        }
    }

    fn current_screen_text(&self) -> Result<String> {
        match &self.lifecycle {
            PaneLifecycle::Live(live) => Ok(live.extract_screen_text()),
            PaneLifecycle::Hibernated {
                snapshot_path,
                screen_preview,
            } => {
                if !screen_preview.is_empty() || !snapshot_path.exists() {
                    Ok(screen_preview.clone())
                } else {
                    Ok(read_hibernation_snapshot(snapshot_path)?.screen_text)
                }
            }
        }
    }

    fn attach_subscriber(&mut self, sub: Option<ClientSubscriber>) {
        if let Some(sub) = sub {
            if let Some(existing) = self
                .subscribers
                .iter_mut()
                .find(|s| s.client_id == sub.client_id)
            {
                existing.tx = sub.tx;
            } else {
                self.subscribers.push(sub);
            }
        }
        self.sync_meta_counts();
    }

    fn detach_subscriber(&mut self, client_id: ClientId) {
        self.subscribers.retain(|s| s.client_id != client_id);
        self.sync_meta_counts();
    }

    fn broadcast_delta(&mut self, seq: u64, bytes: &[u8]) {
        if self.subscribers.is_empty() {
            return;
        }
        let msg = DaemonResponse::OutputDelta {
            pane_id: self.meta.pane_id,
            seq,
            data_b64: encode_base64(bytes),
        };
        self.subscribers.retain(|sub| {
            match sub.tx.try_send(msg.clone()) {
                Ok(()) | Err(TrySendError::Full(_)) => true,
                Err(TrySendError::Disconnected(_)) => false,
            }
        });
        self.meta.attached_clients = self.subscribers.len();
    }
}

/// Core in-memory state machine of the per-user session daemon.
///
/// Can be driven directly in tests (headless mode) or hosted inside [`SessionDaemonServer`]
/// over a Unix domain socket with live PTYs.
pub struct SessionDaemonState {
    started_at: Instant,
    hibernation_dir: PathBuf,
    headless_mode: bool,
    panes: HashMap<PaneId, ManagedPane>,
    idle_exit_timeout: Duration,
    empty_since: Option<Instant>,
    shutdown_requested: bool,
}

impl SessionDaemonState {
    /// Creates a new live daemon state storing hibernation snapshots in `hibernation_dir`.
    pub fn new(hibernation_dir: PathBuf, idle_exit_timeout: Duration) -> Self {
        Self {
            started_at: Instant::now(),
            hibernation_dir,
            headless_mode: false,
            panes: HashMap::new(),
            idle_exit_timeout,
            empty_since: None,
            shutdown_requested: false,
        }
    }

    /// Creates a headless daemon state that runs real `alacritty_terminal::Term`,
    /// `ReplayRing`, and `THIB0001` hibernation without spawning OS shell processes.
    pub fn new_headless(hibernation_dir: PathBuf, idle_exit_timeout: Duration) -> Self {
        let mut s = Self::new(hibernation_dir, idle_exit_timeout);
        s.headless_mode = true;
        s
    }

    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested
    }

    /// Updates and evaluates the idle auto-exit timer based on current pane count
    /// and active connected client count.
    pub fn check_idle_exit(&mut self, active_clients: usize, now: Instant) -> bool {
        if !self.panes.is_empty() || active_clients > 0 {
            self.empty_since = None;
            return false;
        }
        let since = *self.empty_since.get_or_insert(now);
        now.duration_since(since) >= self.idle_exit_timeout
    }

    /// Feeds raw PTY output bytes into a live pane, updating its `Term`, `OscScanner`,
    /// `ReplayRing`, and broadcasting `OutputDelta` to any attached subscribers.
    /// Returns the new sequence number if the pane is live and bytes were non-empty.
    pub fn ingest_pane_output(&mut self, pane_id: PaneId, bytes: &[u8]) -> Option<u64> {
        if bytes.is_empty() {
            return None;
        }
        let pane = self.panes.get_mut(&pane_id)?;
        let PaneLifecycle::Live(live) = &mut pane.lifecycle else {
            return None;
        };
        if let Some(new_cwd) = live.advance_bytes(bytes) {
            pane.meta.cwd = new_cwd;
        }
        let seq = pane.replay.push(bytes.to_vec());
        pane.meta.last_activity_ms = now_unix_ms();
        pane.sync_meta_counts();
        pane.broadcast_delta(seq, bytes);
        Some(seq)
    }

    /// Records process exit for a live pane.
    pub fn mark_pane_exited(&mut self, pane_id: PaneId, exit_code: Option<i32>) {
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.meta.exited = true;
            pane.meta.exit_code = exit_code;
            pane.meta.last_activity_ms = now_unix_ms();
        }
    }

    /// Detaches a disconnected client from every pane it was subscribed to.
    pub fn detach_client_everywhere(&mut self, client_id: ClientId) {
        for pane in self.panes.values_mut() {
            pane.detach_subscriber(client_id);
        }
    }

    /// Returns recorded headless input bytes for a pane (headless test inspection helper).
    pub fn headless_written_input(&self, pane_id: PaneId) -> Option<&[u8]> {
        let pane = self.panes.get(&pane_id)?;
        match &pane.lifecycle {
            PaneLifecycle::Live(live) => Some(live.headless_input_log.as_slice()),
            PaneLifecycle::Hibernated { .. } => None,
        }
    }

    /// Dispatches a single [`DaemonRequest`] against this state.
    ///
    /// When `state_arc` is provided and `headless_mode` is `false`, `SpawnPane` / `WakePane`
    /// spawn real OS PTYs whose reader threads feed output back into `state_arc`.
    pub fn handle_request(
        &mut self,
        req: DaemonRequest,
        client_id: Option<ClientId>,
        subscriber_tx: Option<SyncSender<DaemonResponse>>,
        state_arc: Option<Arc<Mutex<SessionDaemonState>>>,
    ) -> DaemonResponse {
        match req {
            DaemonRequest::Ping => DaemonResponse::Pong {
                pid: std::process::id(),
                version: CURRENT_VERSION.to_string(),
                uptime_secs: self.started_at.elapsed().as_secs(),
            },
            DaemonRequest::ListPanes => {
                let mut panes: Vec<DaemonPaneMeta> = self
                    .panes
                    .values_mut()
                    .map(|p| {
                        p.sync_meta_counts();
                        p.meta.clone()
                    })
                    .collect();
                panes.sort_by_key(|p| (p.created_at_ms, p.pane_id.0));
                DaemonResponse::PaneList { panes }
            }
            DaemonRequest::SpawnPane {
                pane_id,
                cwd,
                shell,
                cols,
                rows,
                scrollback_lines,
            } => {
                if self.panes.contains_key(&pane_id) {
                    return DaemonResponse::Error {
                        message: format!("pane {pane_id} already exists"),
                    };
                }
                match self.spawn_pane_inner(
                    pane_id,
                    cwd,
                    shell,
                    cols,
                    rows,
                    scrollback_lines,
                    None,
                    state_arc,
                ) {
                    Ok(meta) => {
                        self.empty_since = None;
                        DaemonResponse::Spawned { pane: meta }
                    }
                    Err(err) => DaemonResponse::Error {
                        message: format!("failed to spawn pane {pane_id}: {err:#}"),
                    },
                }
            }
            DaemonRequest::AttachPane {
                pane_id,
                have_seq,
                epoch,
            } => {
                let Some(pane) = self.panes.get_mut(&pane_id) else {
                    return DaemonResponse::Error {
                        message: format!("pane {pane_id} not found"),
                    };
                };
                if let (Some(cid), Some(tx)) = (client_id, subscriber_tx) {
                    pane.attach_subscriber(Some(ClientSubscriber { client_id: cid, tx }));
                } else {
                    pane.sync_meta_counts();
                }

                if pane.meta.hibernated {
                    let screen_text = match pane.current_screen_text() {
                        Ok(s) => s,
                        Err(err) => {
                            return DaemonResponse::Error {
                                message: format!("failed to read hibernated screen: {err:#}"),
                            };
                        }
                    };
                    return DaemonResponse::AttachSnapshot {
                        pane_id,
                        epoch: pane.meta.epoch,
                        seq: pane.replay.latest_seq(),
                        screen_bytes_b64: encode_base64(&screen_text_to_snapshot_bytes(
                            &screen_text,
                        )),
                        hibernated: true,
                    };
                }

                if epoch == Some(pane.meta.epoch)
                    && let Some(from_seq) = have_seq
                    && let Some((to_seq, chunks)) = pane.replay.delta_since(from_seq)
                {
                    let chunks_b64 = chunks.into_iter().map(encode_base64).collect();
                    return DaemonResponse::AttachReplay {
                        pane_id,
                        epoch: pane.meta.epoch,
                        from_seq,
                        to_seq,
                        chunks_b64,
                    };
                }

                let screen_text = match pane.current_screen_text() {
                    Ok(s) => s,
                    Err(err) => {
                        return DaemonResponse::Error {
                            message: format!("failed to capture screen snapshot: {err:#}"),
                        };
                    }
                };
                DaemonResponse::AttachSnapshot {
                    pane_id,
                    epoch: pane.meta.epoch,
                    seq: pane.replay.latest_seq(),
                    screen_bytes_b64: encode_base64(&screen_text_to_snapshot_bytes(&screen_text)),
                    hibernated: false,
                }
            }
            DaemonRequest::DetachPane { pane_id } => {
                let Some(pane) = self.panes.get_mut(&pane_id) else {
                    return DaemonResponse::Error {
                        message: format!("pane {pane_id} not found"),
                    };
                };
                if let Some(cid) = client_id {
                    pane.detach_subscriber(cid);
                }
                DaemonResponse::Ok
            }
            DaemonRequest::WriteInput { pane_id, data_b64 } => {
                let Some(bytes) = decode_base64_bytes(&data_b64) else {
                    return DaemonResponse::Error {
                        message: "invalid base64 in write_input".to_string(),
                    };
                };
                let Some(pane) = self.panes.get_mut(&pane_id) else {
                    return DaemonResponse::Error {
                        message: format!("pane {pane_id} not found"),
                    };
                };
                match &mut pane.lifecycle {
                    PaneLifecycle::Live(live) => {
                        if let Some(writer) = live.pty_writer.as_mut() {
                            if let Err(err) =
                                writer.write_all(&bytes).and_then(|()| writer.flush())
                            {
                                return DaemonResponse::Error {
                                    message: format!("failed to write PTY input: {err}"),
                                };
                            }
                        } else {
                            live.headless_input_log.extend_from_slice(&bytes);
                        }
                        pane.meta.last_activity_ms = now_unix_ms();
                        DaemonResponse::Ok
                    }
                    PaneLifecycle::Hibernated { .. } => DaemonResponse::Error {
                        message: format!("pane {pane_id} is hibernated; wake it before writing"),
                    },
                }
            }
            DaemonRequest::ResizePane {
                pane_id,
                cols,
                rows,
            } => {
                let Some(pane) = self.panes.get_mut(&pane_id) else {
                    return DaemonResponse::Error {
                        message: format!("pane {pane_id} not found"),
                    };
                };
                let cols = cols.max(2);
                let rows = rows.max(1);
                pane.meta.cols = cols;
                pane.meta.rows = rows;
                if let PaneLifecycle::Live(live) = &mut pane.lifecycle {
                    live.resize(cols, rows);
                }
                DaemonResponse::Ok
            }
            DaemonRequest::FetchHistoryPage {
                pane_id,
                before_line,
                max_bytes,
            } => {
                let Some(pane) = self.panes.get(&pane_id) else {
                    return DaemonResponse::Error {
                        message: format!("pane {pane_id} not found"),
                    };
                };
                let max_bytes = max_bytes.max(1);
                match &pane.lifecycle {
                    PaneLifecycle::Live(live) => {
                        let all_lines = live.extract_scrollback_lines();
                        let (lines, next_before) =
                            paginate_scrollback_slice(&all_lines, before_line, max_bytes);
                        DaemonResponse::HistoryPage {
                            pane_id,
                            lines,
                            next_before,
                        }
                    }
                    PaneLifecycle::Hibernated { snapshot_path, .. } => {
                        match read_hibernation_history_page(snapshot_path, before_line, max_bytes) {
                            Ok((lines, next_before)) => DaemonResponse::HistoryPage {
                                pane_id,
                                lines,
                                next_before,
                            },
                            Err(err) => DaemonResponse::Error {
                                message: format!("failed to read hibernated history: {err:#}"),
                            },
                        }
                    }
                }
            }
            DaemonRequest::HibernatePane { pane_id } => match self.hibernate_pane(pane_id) {
                Ok(()) => DaemonResponse::Ok,
                Err(err) => DaemonResponse::Error {
                    message: format!("failed to hibernate pane {pane_id}: {err:#}"),
                },
            },
            DaemonRequest::WakePane { pane_id } => match self.wake_pane(pane_id, state_arc) {
                Ok(()) => DaemonResponse::Ok,
                Err(err) => DaemonResponse::Error {
                    message: format!("failed to wake pane {pane_id}: {err:#}"),
                },
            },
            DaemonRequest::KillPane { pane_id } => {
                let Some(pane) = self.panes.remove(&pane_id) else {
                    return DaemonResponse::Error {
                        message: format!("pane {pane_id} not found"),
                    };
                };
                if let PaneLifecycle::Hibernated { snapshot_path, .. } = pane.lifecycle {
                    let _ = fs::remove_file(snapshot_path);
                }
                DaemonResponse::Ok
            }
            DaemonRequest::PrepareUpgrade { successor_socket } => {
                match self.execute_upgrade_handoff_to_socket(&successor_socket) {
                    Ok(()) => DaemonResponse::Ok,
                    Err(err) => DaemonResponse::Error {
                        message: format!("prepare_upgrade failed: {err:#}"),
                    },
                }
            }
            DaemonRequest::Shutdown => {
                self.shutdown_requested = true;
                DaemonResponse::Ok
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_pane_inner(
        &mut self,
        pane_id: PaneId,
        cwd: PathBuf,
        shell: Option<String>,
        cols: u16,
        rows: u16,
        scrollback_lines: usize,
        restored: Option<(&HibernationSnapshot, u64, Vec<ClientSubscriber>)>,
        state_arc: Option<Arc<Mutex<SessionDaemonState>>>,
    ) -> Result<DaemonPaneMeta> {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let shell_path = shell
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| std::env::var("SHELL").ok())
            .unwrap_or_else(|| "/bin/zsh".to_string());
        let spawn_cwd = if cwd.is_dir() {
            cwd
        } else {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
        };

        let mut live = if self.headless_mode {
            LivePaneState::new_headless(cols, rows, scrollback_lines)
        } else {
            spawn_live_pty_pane(
                pane_id,
                &spawn_cwd,
                &shell_path,
                cols,
                rows,
                scrollback_lines,
                state_arc,
            )?
        };

        let (epoch, subscribers, restored_title) = if let Some((snap, next_epoch, subs)) = restored
        {
            live.hydrate_from_snapshot(snap);
            (next_epoch, subs, snap.title.clone())
        } else {
            (1, Vec::new(), None)
        };

        let now = now_unix_ms();
        let meta = DaemonPaneMeta {
            pane_id,
            cwd: spawn_cwd,
            shell: shell_path,
            cols,
            rows,
            scrollback_lines,
            title: restored_title,
            epoch,
            seq: 0,
            hibernated: false,
            exited: false,
            exit_code: None,
            attached_clients: subscribers.len(),
            created_at_ms: now,
            last_activity_ms: now,
        };

        let managed = ManagedPane {
            meta: meta.clone(),
            replay: ReplayRing::new(),
            lifecycle: PaneLifecycle::Live(Box::new(live)),
            subscribers,
        };
        self.panes.insert(pane_id, managed);
        Ok(meta)
    }

    /// Hibernates a live pane by writing its `THIB0001` snapshot to disk and dropping
    /// the live PTY, `Term`, and `ReplayRing` memory while preserving `DaemonPaneMeta`.
    pub fn hibernate_pane(&mut self, pane_id: PaneId) -> Result<()> {
        let Some(pane) = self.panes.get_mut(&pane_id) else {
            bail!("pane {pane_id} not found");
        };
        if matches!(pane.lifecycle, PaneLifecycle::Hibernated { .. }) {
            return Ok(());
        }
        pane.sync_meta_counts();

        let (screen_text, scrollback_lines) = match &pane.lifecycle {
            PaneLifecycle::Live(live) => {
                (live.extract_screen_text(), live.extract_scrollback_lines())
            }
            PaneLifecycle::Hibernated { .. } => return Ok(()),
        };

        let snapshot_path = self.hibernation_dir.join(format!("{pane_id}.thib"));
        let snap = HibernationSnapshot {
            pane_id,
            cwd: pane.meta.cwd.clone(),
            shell: pane.meta.shell.clone(),
            cols: pane.meta.cols,
            rows: pane.meta.rows,
            title: pane.meta.title.clone(),
            screen_text: screen_text.clone(),
            scrollback_lines,
        };
        write_hibernation_snapshot(&snapshot_path, &snap)?;

        // Replace live PTY + terminal state to reclaim OS RAM immediately.
        pane.lifecycle = PaneLifecycle::Hibernated {
            snapshot_path,
            screen_preview: screen_text,
        };
        pane.replay.clear();
        pane.meta.hibernated = true;
        pane.meta.exited = false;
        pane.meta.exit_code = None;
        pane.meta.last_activity_ms = now_unix_ms();
        Ok(())
    }

    /// Wakes a hibernated pane from its `THIB0001` snapshot, bumping `epoch` so
    /// reattaching clients receive an authoritative fresh snapshot.
    pub fn wake_pane(
        &mut self,
        pane_id: PaneId,
        state_arc: Option<Arc<Mutex<SessionDaemonState>>>,
    ) -> Result<()> {
        let (snapshot_path, next_epoch, scrollback_cap, created_at_ms, subscribers) = {
            let Some(pane) = self.panes.get_mut(&pane_id) else {
                bail!("pane {pane_id} not found");
            };
            match &pane.lifecycle {
                PaneLifecycle::Live(_) => return Ok(()),
                PaneLifecycle::Hibernated { snapshot_path, .. } => (
                    snapshot_path.clone(),
                    pane.meta.epoch.saturating_add(1),
                    pane.meta.scrollback_lines,
                    pane.meta.created_at_ms,
                    std::mem::take(&mut pane.subscribers),
                ),
            }
        };

        let snap = read_hibernation_snapshot(&snapshot_path)?;
        self.panes.remove(&pane_id);

        let spawn_res = self.spawn_pane_inner(
            pane_id,
            snap.cwd.clone(),
            Some(snap.shell.clone()),
            snap.cols,
            snap.rows,
            scrollback_cap,
            Some((&snap, next_epoch, subscribers)),
            state_arc,
        );
        match spawn_res {
            Ok(_) => {
                if let Some(pane) = self.panes.get_mut(&pane_id) {
                    pane.meta.created_at_ms = created_at_ms;
                }
                let _ = fs::remove_file(&snapshot_path);
                Ok(())
            }
            Err(err) => {
                // Restore hibernated record if wake spawn failed so pane metadata is not lost.
                let now = now_unix_ms();
                self.panes.insert(
                    pane_id,
                    ManagedPane {
                        meta: DaemonPaneMeta {
                            pane_id,
                            cwd: snap.cwd,
                            shell: snap.shell,
                            cols: snap.cols,
                            rows: snap.rows,
                            scrollback_lines: scrollback_cap,
                            title: snap.title,
                            epoch: next_epoch.saturating_sub(1),
                            seq: 0,
                            hibernated: true,
                            exited: false,
                            exit_code: None,
                            attached_clients: 0,
                            created_at_ms,
                            last_activity_ms: now,
                        },
                        replay: ReplayRing::new(),
                        lifecycle: PaneLifecycle::Hibernated {
                            snapshot_path,
                            screen_preview: snap.screen_text,
                        },
                        subscribers: Vec::new(),
                    },
                );
                Err(err)
            }
        }
    }

    /// Transfers pane manifest and live PTY master FDs over `stream` using `SCM_RIGHTS`.
    /// On successor `Ok` acknowledgement, marks handed-off live panes so their child shells
    /// are NOT killed when this predecessor daemon exits.
    pub fn perform_upgrade_handoff(&mut self, stream: &mut UnixStream) -> Result<()> {
        let mut records = Vec::with_capacity(self.panes.len());
        let mut fds = Vec::new();
        let mut handed_off_panes = Vec::new();

        let mut pane_ids: Vec<PaneId> = self.panes.keys().copied().collect();
        pane_ids.sort_by_key(|id| id.0);

        for pane_id in pane_ids {
            let pane = self.panes.get_mut(&pane_id).unwrap();
            pane.sync_meta_counts();
            let screen_text = pane.current_screen_text().unwrap_or_default();
            match &pane.lifecycle {
                PaneLifecycle::Live(live) => {
                    let fd = live.master_raw_fd();
                    if let Some(raw_fd) = fd {
                        fds.push(raw_fd);
                        handed_off_panes.push(pane_id);
                    }
                    records.push(UpgradePaneRecord {
                        meta: pane.meta.clone(),
                        has_pty_fd: fd.is_some(),
                        screen_text,
                        hibernation_snapshot_path: None,
                    });
                }
                PaneLifecycle::Hibernated { snapshot_path, .. } => {
                    records.push(UpgradePaneRecord {
                        meta: pane.meta.clone(),
                        has_pty_fd: false,
                        screen_text,
                        hibernation_snapshot_path: Some(snapshot_path.clone()),
                    });
                }
            }
        }

        let manifest = UpgradeManifest {
            version: CURRENT_VERSION.to_string(),
            source_pid: std::process::id(),
            panes: records,
            expected_fd_count: fds.len(),
        };
        write_frame(stream, &manifest).context("failed to write upgrade handoff manifest")?;

        for (batch_idx, chunk) in fds.chunks(MAX_HANDOFF_FDS).enumerate() {
            send_fds_over_unix_socket(stream, batch_idx as u8, chunk)
                .with_context(|| format!("failed to send SCM_RIGHTS FD batch {batch_idx}"))?;
        }

        let ack: DaemonResponse =
            read_frame(stream).context("failed to read successor upgrade acknowledgement")?;
        match ack {
            DaemonResponse::Ok => {
                for pane_id in handed_off_panes {
                    if let Some(pane) = self.panes.get_mut(&pane_id)
                        && let PaneLifecycle::Live(live) = &mut pane.lifecycle
                    {
                        live.handed_off = true;
                        live.pty_master = None;
                        live.pty_writer = None;
                    }
                }
                Ok(())
            }
            DaemonResponse::Error { message } => bail!("successor rejected upgrade: {message}"),
            other => bail!("unexpected upgrade ack response: {other:?}"),
        }
    }

    fn execute_upgrade_handoff_to_socket(&mut self, successor_socket: &Path) -> Result<()> {
        let mut stream = UnixStream::connect(successor_socket).with_context(|| {
            format!(
                "failed to connect to successor daemon socket {}",
                successor_socket.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        self.perform_upgrade_handoff(&mut stream)
    }
}

fn spawn_live_pty_pane(
    pane_id: PaneId,
    cwd: &Path,
    shell_path: &str,
    cols: u16,
    rows: u16,
    scrollback_lines: usize,
    state_arc: Option<Arc<Mutex<SessionDaemonState>>>,
) -> Result<LivePaneState> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("failed to open daemon PTY pair")?;

    let mut cmd = CommandBuilder::new(shell_path);
    if shell_path.ends_with("zsh") || shell_path.ends_with("bash") || shell_path.ends_with("fish") {
        cmd.arg("-l");
    }
    cmd.cwd(cwd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "term-emu");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    cmd.env("TERMEMU_PANE_ID", pane_id.0.to_string());
    if std::env::var("LANG").is_err() {
        cmd.env("LANG", "en_US.UTF-8");
    }

    let child = pair
        .slave
        .spawn_command(cmd)
        .with_context(|| format!("failed to spawn daemon shell {shell_path}"))?;
    drop(pair.slave);

    let mut reader = pair
        .master
        .try_clone_reader()
        .context("failed to clone daemon PTY reader")?;
    let writer = pair
        .master
        .take_writer()
        .context("failed to take daemon PTY writer")?;

    let mut live = LivePaneState::new_headless(cols, rows, scrollback_lines);
    let child_arc = Arc::new(Mutex::new(Some(child)));
    live.pty_master = Some(pair.master);
    live.pty_writer = Some(writer);
    live.child = Arc::clone(&child_arc);

    if let Some(state_arc) = state_arc {
        thread::Builder::new()
            .name(format!("daemon-pty-{}", &pane_id.0.to_string()[..8]))
            .spawn(move || {
                let mut buf = vec![0u8; 32 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let mut state = state_arc.lock();
                            if state.ingest_pane_output(pane_id, &buf[..n]).is_none() {
                                // Pane was killed, hibernated, or handed off.
                                break;
                            }
                        }
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                let exit_code = child_arc
                    .lock()
                    .as_mut()
                    .and_then(|c| c.wait().ok())
                    .map(|status| status.exit_code() as i32);
                state_arc.lock().mark_pane_exited(pane_id, exit_code);
            })
            .context("failed to spawn daemon PTY reader thread")?;
    }

    Ok(live)
}

// ============================================================================
// Per-User Session Daemon Server
// ============================================================================

/// Configuration for [`SessionDaemonServer`].
#[derive(Debug, Clone)]
pub struct SessionDaemonConfig {
    pub socket_path: PathBuf,
    pub hibernation_dir: PathBuf,
    pub idle_exit_timeout: Duration,
    pub headless_mode: bool,
}

impl SessionDaemonConfig {
    pub fn for_socket(socket_path: PathBuf) -> Self {
        let hibernation_dir = default_hibernation_dir().unwrap_or_else(|| {
            socket_path
                .parent()
                .unwrap_or_else(|| Path::new("/tmp"))
                .join("hibernated")
        });
        Self {
            socket_path,
            hibernation_dir,
            idle_exit_timeout: Duration::from_secs(IDLE_EXIT_SECS),
            headless_mode: false,
        }
    }
}

/// Listening Unix-domain-socket session daemon server managing terminal panes,
/// replay rings, hibernation snapshots, and zero-downtime FD handoffs.
pub struct SessionDaemonServer {
    socket_path: PathBuf,
    listener: UnixListener,
    state: Arc<Mutex<SessionDaemonState>>,
    stop: Arc<AtomicBool>,
    active_clients: Arc<AtomicUsize>,
    next_client_id: Arc<AtomicU64>,
}

impl SessionDaemonServer {
    /// Binds a `0600`-permission Unix socket listener for the session daemon.
    pub fn bind(config: SessionDaemonConfig) -> Result<Self> {
        if let Some(parent) = config.socket_path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create daemon socket dir {}", parent.display())
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }

        if config.socket_path.exists() {
            // Check whether another daemon is actively listening before removing a stale path.
            if UnixStream::connect(&config.socket_path).is_ok() {
                bail!(
                    "session daemon already listening on {}",
                    config.socket_path.display()
                );
            }
            let _ = fs::remove_file(&config.socket_path);
        }

        let listener = UnixListener::bind(&config.socket_path).with_context(|| {
            format!(
                "failed to bind session daemon socket {}",
                config.socket_path.display()
            )
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&config.socket_path, fs::Permissions::from_mode(0o600))
                .with_context(|| {
                    format!(
                        "failed to set 0600 perms on daemon socket {}",
                        config.socket_path.display()
                    )
                })?;
        }

        listener
            .set_nonblocking(true)
            .context("failed to set daemon listener nonblocking")?;

        let state = if config.headless_mode {
            SessionDaemonState::new_headless(config.hibernation_dir, config.idle_exit_timeout)
        } else {
            SessionDaemonState::new(config.hibernation_dir, config.idle_exit_timeout)
        };

        Ok(Self {
            socket_path: config.socket_path,
            listener,
            state: Arc::new(Mutex::new(state)),
            stop: Arc::new(AtomicBool::new(false)),
            active_clients: Arc::new(AtomicUsize::new(0)),
            next_client_id: Arc::new(AtomicU64::new(1)),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn state(&self) -> Arc<Mutex<SessionDaemonState>> {
        Arc::clone(&self.state)
    }

    pub fn stop_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    /// Runs the accept loop until `Shutdown` is requested, `stop_handle()` is signaled,
    /// or the idle auto-exit timer expires with 0 panes and 0 connected clients.
    pub fn run(&self) -> Result<()> {
        while !self.stop.load(Ordering::Acquire) {
            match self.listener.accept() {
                Ok((stream, _addr)) => {
                    let _ = stream.set_nonblocking(false);
                    let client_id =
                        ClientId(self.next_client_id.fetch_add(1, Ordering::Relaxed));
                    let state = Arc::clone(&self.state);
                    let stop = Arc::clone(&self.stop);
                    let active_clients = Arc::clone(&self.active_clients);
                    active_clients.fetch_add(1, Ordering::AcqRel);

                    let _ = thread::Builder::new()
                        .name(format!("daemon-client-{}", client_id.0))
                        .spawn(move || {
                            serve_client_connection(stream, client_id, state, stop);
                            active_clients.fetch_sub(1, Ordering::AcqRel);
                        });
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    let should_exit = {
                        let mut st = self.state.lock();
                        st.shutdown_requested()
                            || st.check_idle_exit(
                                self.active_clients.load(Ordering::Acquire),
                                Instant::now(),
                            )
                    };
                    if should_exit {
                        self.stop.store(true, Ordering::Release);
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err).context("daemon accept loop failed"),
            }
        }
        Ok(())
    }
}

impl Drop for SessionDaemonServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = fs::remove_file(&self.socket_path);
    }
}

/// Serves a single framed client connection on `stream` until EOF or `Shutdown`.
///
/// Exposed `pub(crate)` / `pub` so unit tests can exercise the full wire server
/// over an in-memory `UnixStream::pair()` without binding filesystem sockets.
pub fn serve_client_connection(
    mut reader_stream: UnixStream,
    client_id: ClientId,
    state: Arc<Mutex<SessionDaemonState>>,
    stop: Arc<AtomicBool>,
) {
    let Ok(mut writer_stream) = reader_stream.try_clone() else {
        return;
    };
    let (tx, rx) = mpsc::sync_channel::<DaemonResponse>(CLIENT_OUTBOUND_QUEUE_CAP);

    let writer_thread = thread::Builder::new()
        .name(format!("daemon-writer-{}", client_id.0))
        .spawn(move || {
            while let Ok(resp) = rx.recv() {
                if write_frame(&mut writer_stream, &resp).is_err() {
                    break;
                }
            }
        });

    loop {
        let req: DaemonRequest = match try_read_frame(&mut reader_stream) {
            Ok(Some(req)) => req,
            Ok(None) | Err(_) => break,
        };
        let is_shutdown = matches!(req, DaemonRequest::Shutdown);
        let resp = {
            let mut st = state.lock();
            st.handle_request(req, Some(client_id), Some(tx.clone()), Some(Arc::clone(&state)))
        };
        if tx.send(resp).is_err() {
            break;
        }
        if is_shutdown {
            stop.store(true, Ordering::Release);
            break;
        }
    }

    state.lock().detach_client_everywhere(client_id);
    drop(tx);
    if let Ok(handle) = writer_thread {
        let _ = handle.join();
    }
}

/// Entrypoint for `term-emu daemon [--socket <path>]`.
pub fn run_session_daemon(socket_path: PathBuf) -> Result<()> {
    let server = SessionDaemonServer::bind(SessionDaemonConfig::for_socket(socket_path))?;
    server.run()
}

// ============================================================================
// Daemon Client & Auto-Spawn Helper
// ============================================================================

/// Structured result returned by [`DaemonClient::ping`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonPong {
    pub pid: u32,
    pub version: String,
    pub uptime_secs: u64,
}

/// Synchronous framed client for communicating with the per-user session daemon.
pub struct DaemonClient {
    stream: UnixStream,
    pending_deltas: VecDeque<DaemonResponse>,
}

impl DaemonClient {
    /// Connects to the session daemon at `socket_path`, retrying briefly up to
    /// [`CONNECT_TIMEOUT`] (150ms) on transient `WouldBlock`/`Again` errors.
    pub fn connect(socket_path: &Path) -> Result<Self> {
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let stream = loop {
            match UnixStream::connect(socket_path) {
                Ok(s) => break s,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!(
                            "failed to connect to session daemon at {}",
                            socket_path.display()
                        )
                    });
                }
            }
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        Ok(Self::from_stream(stream))
    }

    /// Wraps an already-connected `UnixStream` (useful for `UnixStream::pair()` tests).
    pub fn from_stream(stream: UnixStream) -> Self {
        Self {
            stream,
            pending_deltas: VecDeque::new(),
        }
    }

    /// Sends a request frame and waits for the matching non-`OutputDelta` response,
    /// preserving any interleaved asynchronous `OutputDelta` frames in `pending_deltas`.
    pub fn request(&mut self, req: &DaemonRequest) -> Result<DaemonResponse> {
        write_frame(&mut self.stream, req)?;
        loop {
            let resp: DaemonResponse = read_frame(&mut self.stream)?;
            if matches!(resp, DaemonResponse::OutputDelta { .. }) {
                self.pending_deltas.push_back(resp);
                continue;
            }
            return Ok(resp);
        }
    }

    /// Drains any `OutputDelta` frames buffered during previous request/response calls.
    pub fn drain_output_deltas(&mut self) -> Vec<DaemonResponse> {
        self.pending_deltas.drain(..).collect()
    }

    /// Reads the next asynchronous `OutputDelta` (first from buffered deltas, then from socket).
    pub fn read_output_delta(&mut self, timeout: Option<Duration>) -> Result<Option<DaemonResponse>> {
        if let Some(delta) = self.pending_deltas.pop_front() {
            return Ok(Some(delta));
        }
        let prev_timeout = self.stream.read_timeout().ok().flatten();
        let _ = self.stream.set_read_timeout(timeout);
        let res = match try_read_frame::<_, DaemonResponse>(&mut self.stream) {
            Ok(Some(msg)) => Ok(Some(msg)),
            Ok(None) => Ok(None),
            Err(err) => {
                let is_timeout = err.chain().any(|cause| {
                    cause.downcast_ref::<io::Error>().is_some_and(|e| {
                        matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
                    })
                });
                if is_timeout {
                    Ok(None)
                } else {
                    Err(err)
                }
            }
        };
        let _ = self.stream.set_read_timeout(prev_timeout);
        res
    }

    pub fn ping(&mut self) -> Result<DaemonPong> {
        match self.request(&DaemonRequest::Ping)? {
            DaemonResponse::Pong {
                pid,
                version,
                uptime_secs,
            } => Ok(DaemonPong {
                pid,
                version,
                uptime_secs,
            }),
            DaemonResponse::Error { message } => bail!("daemon ping error: {message}"),
            other => bail!("unexpected response to Ping: {other:?}"),
        }
    }

    pub fn list_panes(&mut self) -> Result<Vec<DaemonPaneMeta>> {
        match self.request(&DaemonRequest::ListPanes)? {
            DaemonResponse::PaneList { panes } => Ok(panes),
            DaemonResponse::Error { message } => bail!("daemon list_panes error: {message}"),
            other => bail!("unexpected response to ListPanes: {other:?}"),
        }
    }

    pub fn spawn_pane(
        &mut self,
        pane_id: PaneId,
        cwd: PathBuf,
        shell: Option<String>,
        cols: u16,
        rows: u16,
        scrollback_lines: usize,
    ) -> Result<DaemonPaneMeta> {
        match self.request(&DaemonRequest::SpawnPane {
            pane_id,
            cwd,
            shell,
            cols,
            rows,
            scrollback_lines,
        })? {
            DaemonResponse::Spawned { pane } => Ok(pane),
            DaemonResponse::Error { message } => bail!("daemon spawn_pane error: {message}"),
            other => bail!("unexpected response to SpawnPane: {other:?}"),
        }
    }

    pub fn attach_pane(
        &mut self,
        pane_id: PaneId,
        have_seq: Option<u64>,
        epoch: Option<u64>,
    ) -> Result<DaemonResponse> {
        match self.request(&DaemonRequest::AttachPane {
            pane_id,
            have_seq,
            epoch,
        })? {
            resp @ (DaemonResponse::AttachReplay { .. } | DaemonResponse::AttachSnapshot { .. }) => {
                Ok(resp)
            }
            DaemonResponse::Error { message } => bail!("daemon attach_pane error: {message}"),
            other => bail!("unexpected response to AttachPane: {other:?}"),
        }
    }

    pub fn detach_pane(&mut self, pane_id: PaneId) -> Result<()> {
        expect_ok(self.request(&DaemonRequest::DetachPane { pane_id })?, "DetachPane")
    }

    pub fn write_input(&mut self, pane_id: PaneId, data: &[u8]) -> Result<()> {
        expect_ok(
            self.request(&DaemonRequest::WriteInput {
                pane_id,
                data_b64: encode_base64(data),
            })?,
            "WriteInput",
        )
    }

    pub fn resize_pane(&mut self, pane_id: PaneId, cols: u16, rows: u16) -> Result<()> {
        expect_ok(
            self.request(&DaemonRequest::ResizePane {
                pane_id,
                cols,
                rows,
            })?,
            "ResizePane",
        )
    }

    pub fn fetch_history_page(
        &mut self,
        pane_id: PaneId,
        before_line: i64,
        max_bytes: usize,
    ) -> Result<(Vec<String>, Option<i64>)> {
        match self.request(&DaemonRequest::FetchHistoryPage {
            pane_id,
            before_line,
            max_bytes,
        })? {
            DaemonResponse::HistoryPage {
                lines, next_before, ..
            } => Ok((lines, next_before)),
            DaemonResponse::Error { message } => {
                bail!("daemon fetch_history_page error: {message}")
            }
            other => bail!("unexpected response to FetchHistoryPage: {other:?}"),
        }
    }

    pub fn hibernate_pane(&mut self, pane_id: PaneId) -> Result<()> {
        expect_ok(
            self.request(&DaemonRequest::HibernatePane { pane_id })?,
            "HibernatePane",
        )
    }

    pub fn wake_pane(&mut self, pane_id: PaneId) -> Result<()> {
        expect_ok(
            self.request(&DaemonRequest::WakePane { pane_id })?,
            "WakePane",
        )
    }

    pub fn kill_pane(&mut self, pane_id: PaneId) -> Result<()> {
        expect_ok(
            self.request(&DaemonRequest::KillPane { pane_id })?,
            "KillPane",
        )
    }

    pub fn prepare_upgrade(&mut self, successor_socket: PathBuf) -> Result<()> {
        expect_ok(
            self.request(&DaemonRequest::PrepareUpgrade { successor_socket })?,
            "PrepareUpgrade",
        )
    }

    pub fn shutdown(&mut self) -> Result<()> {
        expect_ok(self.request(&DaemonRequest::Shutdown)?, "Shutdown")
    }
}

fn expect_ok(resp: DaemonResponse, op: &str) -> Result<()> {
    match resp {
        DaemonResponse::Ok => Ok(()),
        DaemonResponse::Error { message } => bail!("daemon {op} error: {message}"),
        other => bail!("unexpected response to {op}: {other:?}"),
    }
}

/// Connects to an already-running session daemon on `socket_path`, or spawns a
/// detached `binary daemon --socket <socket_path>` process and waits up to 1 second
/// for it to accept connections and respond to `Ping`.
pub fn ensure_daemon_running(socket_path: &Path, binary: &Path) -> Result<DaemonClient> {
    if let Ok(mut client) = DaemonClient::connect(socket_path)
        && client.ping().is_ok()
    {
        return Ok(client);
    }

    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!("failed to create daemon socket dir {}", parent.display())
        })?;
    }

    let mut cmd = Command::new(binary);
    cmd.arg("daemon")
        .arg("--socket")
        .arg(socket_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `libc::setsid` is async-signal-safe and detaches the spawned daemon
        // into its own session so GUI termination does not SIGHUP daemon shells.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
    }

    cmd.spawn()
        .with_context(|| format!("failed to spawn session daemon binary {}", binary.display()))?;

    let deadline = Instant::now() + ENSURE_DAEMON_WAIT_TIMEOUT;
    loop {
        if let Ok(mut client) = DaemonClient::connect(socket_path)
            && client.ping().is_ok()
        {
            return Ok(client);
        }
        if Instant::now() >= deadline {
            bail!(
                "timed out waiting for session daemon at {} after {:?}",
                socket_path.display(),
                ENSURE_DAEMON_WAIT_TIMEOUT
            );
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon_protocol::{CHEAP_REPLAY_BYTES, HIBERNATION_MAGIC};
    use std::fs::File;

    fn make_unix_pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: `fds` is a valid 2-element `c_int` array; on success `pipe` populates
        // two brand-new open file descriptors that we immediately wrap in `OwnedFd`.
        let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
        assert_eq!(rc, 0, "pipe() failed: {}", io::Error::last_os_error());
        // SAFETY: `fds[0]` and `fds[1]` are fresh, uniquely owned FDs returned by `pipe()`.
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    #[test]
    fn scm_rights_transfers_pipe_fd_across_unix_socketpair() {
        let (sock_a, sock_b) = UnixStream::pair().unwrap();
        let (read_end, write_end) = make_unix_pipe();

        // Transfer the read end of the OS pipe over the Unix socketpair via SCM_RIGHTS.
        send_fds_over_unix_socket(&sock_a, 0x42, &[read_end.as_raw_fd()]).unwrap();
        drop(read_end);

        let (tag, mut received) = recv_fds_over_unix_socket(&sock_b).unwrap();
        assert_eq!(tag, 0x42);
        assert_eq!(received.len(), 1);
        let recv_fd = received.pop().unwrap();

        let mut writer = File::from(write_end);
        let mut reader = File::from(recv_fd);
        writer.write_all(b"zero-downtime-pty-handoff").unwrap();
        drop(writer);

        let mut buf = String::new();
        reader.read_to_string(&mut buf).unwrap();
        assert_eq!(buf, "zero-downtime-pty-handoff");
    }

    #[test]
    fn scm_rights_transfers_multiple_fds_and_enforces_batch_cap() {
        let (sock_a, sock_b) = UnixStream::pair().unwrap();
        let mut pipes = Vec::new();
        let mut raw_read_fds = Vec::new();
        for _ in 0..4 {
            let (r, w) = make_unix_pipe();
            raw_read_fds.push(r.as_raw_fd());
            pipes.push((r, w));
        }

        send_fds_over_unix_socket(&sock_a, 7, &raw_read_fds).unwrap();
        let (tag, received) = recv_fds_over_unix_socket(&sock_b).unwrap();
        assert_eq!(tag, 7);
        assert_eq!(received.len(), 4);

        for (idx, (recv_fd, (_orig_r, write_end))) in
            received.into_iter().zip(pipes).enumerate()
        {
            let mut w = File::from(write_end);
            let mut r = File::from(recv_fd);
            let payload = format!("pane-{idx}");
            w.write_all(payload.as_bytes()).unwrap();
            drop(w);
            let mut got = String::new();
            r.read_to_string(&mut got).unwrap();
            assert_eq!(got, payload);
        }

        // Batch exceeding MAX_HANDOFF_FDS is rejected cleanly.
        let too_many = vec![0 as RawFd; MAX_HANDOFF_FDS + 1];
        assert!(send_fds_over_unix_socket(&sock_a, 0, &too_many).is_err());

        // Multi-batch handoff (> MAX_HANDOFF_FDS total, e.g. 16 + 4 = 20 FDs) works back-to-back.
        let mut batch_pipes = Vec::new();
        let mut batch_raw_fds = Vec::new();
        for _ in 0..(MAX_HANDOFF_FDS + 4) {
            let (r, w) = make_unix_pipe();
            batch_raw_fds.push(r.as_raw_fd());
            batch_pipes.push((r, w));
        }
        for (batch_idx, chunk) in batch_raw_fds.chunks(MAX_HANDOFF_FDS).enumerate() {
            send_fds_over_unix_socket(&sock_a, batch_idx as u8, chunk).unwrap();
        }
        let (tag0, mut fds0) = recv_fds_over_unix_socket(&sock_b).unwrap();
        let (tag1, mut fds1) = recv_fds_over_unix_socket(&sock_b).unwrap();
        assert_eq!(tag0, 0);
        assert_eq!(fds0.len(), MAX_HANDOFF_FDS);
        assert_eq!(tag1, 1);
        assert_eq!(fds1.len(), 4);
        fds0.append(&mut fds1);
        for (idx, (recv_fd, (_orig_r, write_end))) in
            fds0.into_iter().zip(batch_pipes).enumerate()
        {
            let mut w = File::from(write_end);
            let mut r = File::from(recv_fd);
            let msg = format!("batch-fd-{idx}");
            w.write_all(msg.as_bytes()).unwrap();
            drop(w);
            let mut got = String::new();
            r.read_to_string(&mut got).unwrap();
            assert_eq!(got, msg);
        }
    }

    #[test]
    fn launch_agent_plist_contains_binary_and_socket() {
        let binary = Path::new("/Applications/TermEmu.app/Contents/MacOS/term-emu");
        let socket = Path::new("/Users/justin/Library/Application Support/term-emu/daemon.sock");
        let plist = format_macos_launch_agent_plist(binary, socket);

        assert!(plist.contains(MACOS_LAUNCH_AGENT_LABEL));
        assert!(plist.contains("<string>/Applications/TermEmu.app/Contents/MacOS/term-emu</string>"));
        assert!(plist.contains("<string>daemon</string>"));
        assert!(plist.contains("<string>--socket</string>"));
        assert!(plist.contains(
            "<string>/Users/justin/Library/Application Support/term-emu/daemon.sock</string>"
        ));
        assert!(plist.contains("<key>KeepAlive</key>\n    <false/>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n    <false/>"));
        assert!(plist.contains("<key>ProcessType</key>\n    <string>Interactive</string>"));

        let agent_path = macos_launch_agent_path().unwrap();
        assert!(
            agent_path
                .to_string_lossy()
                .ends_with("Library/LaunchAgents/com.termemu.session-daemon.plist")
        );

        let sock_path = default_daemon_socket_path().unwrap();
        assert!(sock_path.ends_with("term-emu/daemon.sock"));
        let hib_dir = default_hibernation_dir().unwrap();
        assert!(hib_dir.ends_with("term-emu/hibernated"));
    }

    #[test]
    fn replay_and_hibernation_lifecycle_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = SessionDaemonState::new_headless(
            dir.path().to_path_buf(),
            Duration::from_secs(IDLE_EXIT_SECS),
        );
        let pane_id = PaneId::new();

        // 1. Spawn headless pane.
        let spawned = state.handle_request(
            DaemonRequest::SpawnPane {
                pane_id,
                cwd: dir.path().to_path_buf(),
                shell: Some("/bin/zsh".to_string()),
                cols: 80,
                rows: 4,
                scrollback_lines: 1000,
            },
            None,
            None,
            None,
        );
        let meta = match spawned {
            DaemonResponse::Spawned { pane } => pane,
            other => panic!("expected Spawned, got {other:?}"),
        };
        assert_eq!(meta.epoch, 1);
        assert!(!meta.hibernated);

        // 2. Feed scrollback + screen output and verify cheap AttachReplay.
        let mut last_seq = 0;
        for i in 0..10 {
            let line = format!("history-line-{i:02}\r\n");
            last_seq = state.ingest_pane_output(pane_id, line.as_bytes()).unwrap();
        }
        let s_visible = state
            .ingest_pane_output(pane_id, b"screen-ready$ ")
            .unwrap();
        assert_eq!(s_visible, last_seq + 1);

        // Client with matching epoch & recent seq gets AttachReplay.
        match state.handle_request(
            DaemonRequest::AttachPane {
                pane_id,
                have_seq: Some(last_seq),
                epoch: Some(1),
            },
            None,
            None,
            None,
        ) {
            DaemonResponse::AttachReplay {
                epoch,
                from_seq,
                to_seq,
                chunks_b64,
                ..
            } => {
                assert_eq!(epoch, 1);
                assert_eq!(from_seq, last_seq);
                assert_eq!(to_seq, s_visible);
                assert_eq!(chunks_b64.len(), 1);
                assert_eq!(
                    decode_base64_bytes(&chunks_b64[0]).unwrap(),
                    b"screen-ready$ "
                );
            }
            other => panic!("expected AttachReplay, got {other:?}"),
        }

        // Client with mismatched epoch gets full AttachSnapshot.
        match state.handle_request(
            DaemonRequest::AttachPane {
                pane_id,
                have_seq: Some(last_seq),
                epoch: Some(99),
            },
            None,
            None,
            None,
        ) {
            DaemonResponse::AttachSnapshot {
                epoch,
                seq,
                screen_bytes_b64,
                hibernated,
                ..
            } => {
                assert_eq!(epoch, 1);
                assert_eq!(seq, s_visible);
                assert!(!hibernated);
                let screen =
                    String::from_utf8(decode_base64_bytes(&screen_bytes_b64).unwrap()).unwrap();
                assert!(screen.contains("screen-ready$"));
            }
            other => panic!("expected AttachSnapshot, got {other:?}"),
        }

        // 3. Hibernate pane -> writes THIB0001 file and marks hibernated.
        assert_eq!(
            state.handle_request(DaemonRequest::HibernatePane { pane_id }, None, None, None),
            DaemonResponse::Ok
        );
        let snap_path = dir.path().join(format!("{pane_id}.thib"));
        assert!(snap_path.exists());
        assert!(fs::read(&snap_path).unwrap().starts_with(HIBERNATION_MAGIC));

        // Attaching to hibernated pane returns AttachSnapshot with hibernated = true.
        match state.handle_request(
            DaemonRequest::AttachPane {
                pane_id,
                have_seq: Some(s_visible),
                epoch: Some(1),
            },
            None,
            None,
            None,
        ) {
            DaemonResponse::AttachSnapshot {
                hibernated,
                screen_bytes_b64,
                ..
            } => {
                assert!(hibernated);
                let screen =
                    String::from_utf8(decode_base64_bytes(&screen_bytes_b64).unwrap()).unwrap();
                assert!(screen.contains("screen-ready$"));
            }
            other => panic!("expected hibernated AttachSnapshot, got {other:?}"),
        }

        // FetchHistoryPage works directly against the hibernated THIB0001 file!
        match state.handle_request(
            DaemonRequest::FetchHistoryPage {
                pane_id,
                before_line: 0,
                max_bytes: 4096,
            },
            None,
            None,
            None,
        ) {
            DaemonResponse::HistoryPage { lines, .. } => {
                assert!(lines.iter().any(|l| l.contains("history-line-00")));
            }
            other => panic!("expected HistoryPage, got {other:?}"),
        }

        // 4. Wake pane -> increments epoch to 2, restores screen & scrollback, deletes .thib file.
        assert_eq!(
            state.handle_request(DaemonRequest::WakePane { pane_id }, None, None, None),
            DaemonResponse::Ok
        );
        assert!(!snap_path.exists());

        // Old client presenting epoch=1 now gets full AttachSnapshot with epoch=2.
        match state.handle_request(
            DaemonRequest::AttachPane {
                pane_id,
                have_seq: Some(0),
                epoch: Some(1),
            },
            None,
            None,
            None,
        ) {
            DaemonResponse::AttachSnapshot {
                epoch,
                hibernated,
                screen_bytes_b64,
                ..
            } => {
                assert_eq!(epoch, 2);
                assert!(!hibernated);
                let screen =
                    String::from_utf8(decode_base64_bytes(&screen_bytes_b64).unwrap()).unwrap();
                assert!(screen.contains("screen-ready$"));
            }
            other => panic!("expected woken AttachSnapshot, got {other:?}"),
        }

        // Scrollback history also survived the hibernate -> disk -> wake roundtrip!
        match state.handle_request(
            DaemonRequest::FetchHistoryPage {
                pane_id,
                before_line: 0,
                max_bytes: 4096,
            },
            None,
            None,
            None,
        ) {
            DaemonResponse::HistoryPage { lines, .. } => {
                assert!(lines.iter().any(|l| l.contains("history-line-00")));
            }
            other => panic!("expected post-wake HistoryPage, got {other:?}"),
        }

        // 5. Pushing > CHEAP_REPLAY_BYTES forces snapshot fallback even when epoch matches.
        let mut big_seq = 0;
        for _ in 0..20 {
            big_seq = state
                .ingest_pane_output(pane_id, &vec![b'a'; 4096])
                .unwrap();
        }
        const { assert!(20 * 4096 > CHEAP_REPLAY_BYTES) };
        match state.handle_request(
            DaemonRequest::AttachPane {
                pane_id,
                have_seq: Some(0),
                epoch: Some(2),
            },
            None,
            None,
            None,
        ) {
            DaemonResponse::AttachSnapshot { epoch, seq, .. } => {
                assert_eq!(epoch, 2);
                assert_eq!(seq, big_seq);
            }
            other => panic!("expected snapshot fallback past 64 KiB, got {other:?}"),
        }

        // 6. Kill pane & verify idle auto-exit behavior.
        assert_eq!(
            state.handle_request(DaemonRequest::KillPane { pane_id }, None, None, None),
            DaemonResponse::Ok
        );
        assert_eq!(state.pane_count(), 0);

        let t0 = Instant::now();
        // Still has an active client -> does not exit.
        assert!(!state.check_idle_exit(1, t0));
        // 0 panes & 0 clients -> starts timer, exits after IDLE_EXIT_SECS.
        assert!(!state.check_idle_exit(0, t0));
        assert!(!state.check_idle_exit(0, t0 + Duration::from_secs(IDLE_EXIT_SECS - 1)));
        assert!(state.check_idle_exit(0, t0 + Duration::from_secs(IDLE_EXIT_SECS)));
    }

    #[test]
    fn client_and_server_roundtrip_over_socketpair() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(SessionDaemonState::new_headless(
            dir.path().to_path_buf(),
            Duration::from_secs(IDLE_EXIT_SECS),
        )));
        let stop = Arc::new(AtomicBool::new(false));
        let (server_sock, client_sock) = UnixStream::pair().unwrap();

        let state_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);
        let server_thread = thread::spawn(move || {
            serve_client_connection(server_sock, ClientId(1), state_bg, stop_bg);
        });

        let mut client = DaemonClient::from_stream(client_sock);
        let pong = client.ping().unwrap();
        assert_eq!(pong.pid, std::process::id());
        assert_eq!(pong.version, CURRENT_VERSION);

        let pane_id = PaneId::new();
        let meta = client
            .spawn_pane(
                pane_id,
                dir.path().to_path_buf(),
                Some("/bin/zsh".to_string()),
                100,
                24,
                500,
            )
            .unwrap();
        assert_eq!(meta.pane_id, pane_id);

        // Attach to subscribe to live OutputDelta stream.
        let attach = client.attach_pane(pane_id, None, None).unwrap();
        assert!(matches!(attach, DaemonResponse::AttachSnapshot { .. }));

        // Push live output on the server side and verify client receives OutputDelta.
        state
            .lock()
            .ingest_pane_output(pane_id, b"hello from daemon\r\n");

        client.write_input(pane_id, b"echo hi\n").unwrap();
        assert_eq!(
            state.lock().headless_written_input(pane_id),
            Some(b"echo hi\n".as_slice())
        );

        let deltas = client.drain_output_deltas();
        assert!(
            !deltas.is_empty()
                || client
                    .read_output_delta(Some(Duration::from_millis(200)))
                    .unwrap()
                    .is_some()
        );
        // When no further deltas arrive, read_output_delta returns Ok(None) cleanly on timeout.
        assert_eq!(
            client
                .read_output_delta(Some(Duration::from_millis(20)))
                .unwrap(),
            None
        );

        client.resize_pane(pane_id, 132, 40).unwrap();
        let list = client.list_panes().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].cols, 132);
        assert_eq!(list[0].rows, 40);

        client.hibernate_pane(pane_id).unwrap();
        client.wake_pane(pane_id).unwrap();
        client.detach_pane(pane_id).unwrap();
        client.kill_pane(pane_id).unwrap();
        client.shutdown().unwrap();

        assert!(stop.load(Ordering::Acquire));
        server_thread.join().unwrap();
    }

    #[test]
    fn upgrade_handoff_transfers_manifest_over_socketpair() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = SessionDaemonState::new_headless(
            dir.path().to_path_buf(),
            Duration::from_secs(IDLE_EXIT_SECS),
        );
        let pane_id = PaneId::new();
        let _ = state.handle_request(
            DaemonRequest::SpawnPane {
                pane_id,
                cwd: dir.path().to_path_buf(),
                shell: Some("/bin/zsh".to_string()),
                cols: 80,
                rows: 24,
                scrollback_lines: 100,
            },
            None,
            None,
            None,
        );
        state.ingest_pane_output(pane_id, b"before-upgrade");

        let (mut old_stream, mut new_stream) = UnixStream::pair().unwrap();
        let receiver = thread::spawn(move || receive_upgrade_handoff(&mut new_stream).unwrap());

        state.perform_upgrade_handoff(&mut old_stream).unwrap();
        let handoff = receiver.join().unwrap();
        assert_eq!(handoff.manifest.panes.len(), 1);
        assert_eq!(handoff.manifest.panes[0].meta.pane_id, pane_id);
        assert!(handoff.manifest.panes[0].screen_text.contains("before-upgrade"));
        assert_eq!(handoff.pty_master_fds.len(), 0);
    }
}
