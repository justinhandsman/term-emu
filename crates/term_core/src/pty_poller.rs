//! High-throughput non-blocking PTY batch drainer and process-wide idle Unix poller.
//!
//! Two complementary optimizations for terminal I/O on macOS / Unix:
//! 1. **1 KiB PTY refill batching**: macOS kernel PTY buffers are only 1024 bytes. When a
//!    non-blocking `read()` returns `>= 1024` bytes (buffer saturated), a fast producer is
//!    actively refilling the kernel buffer on another core. Retrying `EAGAIN` up to
//!    [`REFILL_RETRIES`] times within [`PTY_BATCH_BUDGET`] coalesces bursts into 64 KiB
//!    chunks instead of paying a lock + parse + wakeup round-trip every 1 KiB.
//! 2. **Zero-thread idle polling**: active PTY reader threads park their file descriptor onto
//!    a single process-wide [`IdlePtyPoller`] thread (`"term-pty-poller"`) and exit after
//!    [`PTY_READER_IDLE`] of silence. Quiet terminals hold zero dedicated reader threads and
//!    wake immediately on `POLLIN` / `POLLHUP` / `POLLERR`.

use std::time::Duration;

/// Target batch buffer size per PTY drain cycle (64 KiB).
pub const PTY_BATCH_BYTES: usize = 64 * 1024;
/// Maximum wall-clock time spent coalescing refills into a single batch.
pub const PTY_BATCH_BUDGET: Duration = Duration::from_millis(3);
/// Kernel PTY buffer saturation threshold on macOS (1 KiB).
pub const PTY_SATURATED_BYTES: usize = 1024;
/// Maximum consecutive `EAGAIN` refill retries after a saturated read within [`PTY_BATCH_BUDGET`].
pub const REFILL_RETRIES: usize = 64;
/// Duration of silence before an active PTY reader parks on [`IdlePtyPoller`] and exits.
pub const PTY_READER_IDLE: Duration = Duration::from_secs(2);

/// Result of a non-blocking PTY drain attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrainStatus {
    /// Read `n > 0` bytes into the caller's buffer.
    Data(usize),
    /// No data is immediately available (`EAGAIN` / `EWOULDBLOCK`).
    WouldBlock,
    /// Peer closed the PTY / pipe (`read` returned 0 or `EIO`).
    Eof,
}

/// Readiness flags observed by `poll(2)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PollReadiness {
    pub readable: bool,
    pub hangup: bool,
    pub error: bool,
}

impl PollReadiness {
    #[inline]
    pub fn any(self) -> bool {
        self.readable || self.hangup || self.error
    }
}

/// Unique registration token for an FD parked on [`IdlePtyPoller`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PollerToken(u64);

#[cfg(unix)]
mod unix_impl {
    use super::{
        DrainStatus, PTY_BATCH_BUDGET, PTY_BATCH_BYTES, PTY_SATURATED_BYTES, PollReadiness,
        PollerToken, REFILL_RETRIES,
    };
    use parking_lot::Mutex;
    use std::io::{self, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, OnceLock};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    /// Duplicates `fd` with `FD_CLOEXEC` atomically so ownership is isolated from `MasterPty`.
    pub fn dup_cloexec(fd: RawFd) -> io::Result<OwnedFd> {
        let duped = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if duped >= 0 {
            return Ok(unsafe { OwnedFd::from_raw_fd(duped) });
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINVAL) {
            return Err(err);
        }
        // Fallback for older platforms without F_DUPFD_CLOEXEC.
        let duped = unsafe { libc::dup(fd) };
        if duped < 0 {
            return Err(io::Error::last_os_error());
        }
        let owned = unsafe { OwnedFd::from_raw_fd(duped) };
        set_cloexec(owned.as_raw_fd())?;
        Ok(owned)
    }

    /// Sets `FD_CLOEXEC` on a file descriptor.
    pub fn set_cloexec(fd: RawFd) -> io::Result<()> {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if (flags & libc::FD_CLOEXEC) == 0 {
            let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Configures `O_NONBLOCK` on `fd`.
    pub fn set_nonblocking(fd: RawFd, nonblocking: bool) -> io::Result<()> {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let desired = if nonblocking {
            flags | libc::O_NONBLOCK
        } else {
            flags & !libc::O_NONBLOCK
        };
        if desired != flags {
            let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, desired) };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Polls a single FD for `POLLIN` / `POLLHUP` / `POLLERR` up to `timeout`.
    pub fn poll_fd_readable(fd: RawFd, timeout: Duration) -> io::Result<PollReadiness> {
        let timeout_ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                return Ok(PollReadiness::default());
            }
            return Ok(readiness_from_revents(pfd.revents));
        }
    }

    #[inline]
    fn readiness_from_revents(revents: libc::c_short) -> PollReadiness {
        PollReadiness {
            readable: (revents & libc::POLLIN) != 0,
            hangup: (revents & libc::POLLHUP) != 0,
            error: (revents & (libc::POLLERR | libc::POLLNVAL)) != 0,
        }
    }

    /// Ensures `O_NONBLOCK` is set on `fd` and drains up to `buf.len()` bytes using
    /// [`PTY_BATCH_BUDGET`] and macOS 1 KiB refill retries.
    pub fn drain_pty_nonblocking(fd: RawFd, buf: &mut [u8]) -> io::Result<DrainStatus> {
        drain_pty_nonblocking_with_budget(fd, buf, PTY_BATCH_BUDGET)
    }

    /// Ensures `O_NONBLOCK` is set on `fd` and drains up to `buf.len()` bytes within `budget`.
    pub fn drain_pty_nonblocking_with_budget(
        fd: RawFd,
        buf: &mut [u8],
        budget: Duration,
    ) -> io::Result<DrainStatus> {
        set_nonblocking(fd, true)?;
        drain_pty_already_nonblocking(fd, buf, budget)
    }

    /// Hot-path non-blocking batch drainer for an FD already configured with `O_NONBLOCK`.
    pub fn drain_pty_already_nonblocking(
        fd: RawFd,
        buf: &mut [u8],
        budget: Duration,
    ) -> io::Result<DrainStatus> {
        if buf.is_empty() {
            return Ok(DrainStatus::WouldBlock);
        }

        let mut total = 0usize;
        let mut last_read = 0usize;
        let mut refill_retries = 0usize;
        let mut start: Option<Instant> = None;

        while total < buf.len() {
            let n = unsafe {
                libc::read(
                    fd,
                    buf.as_mut_ptr().add(total).cast::<libc::c_void>(),
                    buf.len() - total,
                )
            };
            if n > 0 {
                let n = n as usize;
                if total == 0 {
                    start = Some(Instant::now());
                }
                total += n;
                last_read = n;
                refill_retries = 0;

                if total >= buf.len() {
                    break;
                }
                if start.is_some_and(|t| t.elapsed() >= budget) {
                    break;
                }
                continue;
            }
            if n == 0 {
                return if total > 0 {
                    Ok(DrainStatus::Data(total))
                } else {
                    Ok(DrainStatus::Eof)
                };
            }

            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if err.kind() == io::ErrorKind::WouldBlock {
                if total == 0 {
                    return Ok(DrainStatus::WouldBlock);
                }
                // macOS 1 KiB kernel PTY buffer was saturated on the previous read:
                // give the producer on another core a short chance to refill within budget.
                if last_read >= PTY_SATURATED_BYTES
                    && refill_retries < REFILL_RETRIES
                    && start.is_some_and(|t| t.elapsed() < budget)
                {
                    refill_retries += 1;
                    thread::yield_now();
                    continue;
                }
                return Ok(DrainStatus::Data(total));
            }
            if err.raw_os_error() == Some(libc::EIO) {
                // Closing the slave side of a Unix PTY surfaces as EIO on master read.
                return if total > 0 {
                    Ok(DrainStatus::Data(total))
                } else {
                    Ok(DrainStatus::Eof)
                };
            }
            return if total > 0 {
                Ok(DrainStatus::Data(total))
            } else {
                Err(err)
            };
        }

        Ok(DrainStatus::Data(total))
    }

    /// Stateful 64 KiB non-blocking batch reader for a Unix PTY master (or pipe) FD.
    pub struct PtyBatchReader {
        fd: Arc<OwnedFd>,
        buf: Vec<u8>,
        budget: Duration,
    }

    impl PtyBatchReader {
        /// Configures `O_NONBLOCK` once and allocates a 64 KiB batch buffer.
        pub fn new(fd: Arc<OwnedFd>) -> io::Result<Self> {
            Self::with_config(fd, PTY_BATCH_BYTES, PTY_BATCH_BUDGET)
        }

        /// Configures `O_NONBLOCK` once with custom buffer size and batch budget.
        pub fn with_config(
            fd: Arc<OwnedFd>,
            batch_bytes: usize,
            budget: Duration,
        ) -> io::Result<Self> {
            set_nonblocking(fd.as_raw_fd(), true)?;
            Ok(Self {
                fd,
                buf: vec![0u8; batch_bytes.max(1024)],
                budget,
            })
        }

        /// Drains a batch of up to 64 KiB from the FD without blocking indefinitely.
        #[inline]
        pub fn drain(&mut self) -> io::Result<DrainStatus> {
            drain_pty_already_nonblocking(self.fd.as_raw_fd(), &mut self.buf, self.budget)
        }

        /// Returns the first `n` bytes read by the last [`Self::drain`] call.
        #[inline]
        pub fn slice(&self, n: usize) -> &[u8] {
            &self.buf[..n.min(self.buf.len())]
        }

        /// Waits for the FD to become readable (or hang up) up to `timeout`.
        #[inline]
        pub fn poll_readable(&self, timeout: Duration) -> io::Result<PollReadiness> {
            poll_fd_readable(self.fd.as_raw_fd(), timeout)
        }

        #[inline]
        pub fn raw_fd(&self) -> RawFd {
            self.fd.as_raw_fd()
        }
    }

    /// Wraps a PTY writer so `O_NONBLOCK` on the shared master Open File Description
    /// never causes partial or failed `write_all` on large pastes or DA/DSR responses.
    pub struct NonBlockingSafeWriter {
        inner: Box<dyn Write + Send>,
        fd: Arc<OwnedFd>,
    }

    impl NonBlockingSafeWriter {
        pub fn new(inner: Box<dyn Write + Send>, fd: Arc<OwnedFd>) -> Self {
            Self { inner, fd }
        }

        fn wait_writable(&self, deadline: Instant) -> io::Result<bool> {
            let now = Instant::now();
            if now >= deadline {
                return Ok(false);
            }
            let wait_ms = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(50))
                .as_millis()
                .max(1) as libc::c_int;
            let mut pfd = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            loop {
                let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
                if rc < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(err);
                }
                if rc == 0 {
                    return Ok(Instant::now() < deadline);
                }
                if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "PTY master closed during write",
                    ));
                }
                return Ok(true);
            }
        }
    }

    impl Write for NonBlockingSafeWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match self.inner.write(buf) {
                    Ok(n) => return Ok(n),
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        if !self.wait_writable(deadline)? {
                            return Err(err);
                        }
                    }
                    Err(err) => return Err(err),
                }
            }
        }

        fn write_all(&mut self, mut buf: &[u8]) -> io::Result<()> {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !buf.is_empty() {
                match self.inner.write(buf) {
                    Ok(0) => {
                        return Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "failed to write whole buffer to PTY",
                        ));
                    }
                    Ok(n) => buf = &buf[n..],
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        if !self.wait_writable(deadline)? {
                            return Err(err);
                        }
                    }
                    Err(err) => return Err(err),
                }
            }
            Ok(())
        }

        fn flush(&mut self) -> io::Result<()> {
            loop {
                match self.inner.flush() {
                    Ok(()) => return Ok(()),
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                    Err(err) => return Err(err),
                }
            }
        }
    }

    struct ParkedEntry {
        token: PollerToken,
        fd: Arc<OwnedFd>,
        on_ready: Box<dyn FnOnce(PollReadiness) + Send>,
    }

    struct PollerState {
        entries: Vec<ParkedEntry>,
        shutdown: bool,
    }

    struct PollerShared {
        state: Mutex<PollerState>,
        wake_write: OwnedFd,
        next_token: AtomicU64,
    }

    impl PollerShared {
        fn wake(&self) {
            let byte = [1u8; 1];
            let _ = unsafe {
                libc::write(
                    self.wake_write.as_raw_fd(),
                    byte.as_ptr().cast::<libc::c_void>(),
                    1,
                )
            };
        }
    }

    struct PollerInner {
        shared: Arc<PollerShared>,
        thread: Mutex<Option<JoinHandle<()>>>,
    }

    impl Drop for PollerInner {
        fn drop(&mut self) {
            {
                let mut state = self.shared.state.lock();
                state.shutdown = true;
                state.entries.clear();
            }
            self.shared.wake();
            if let Some(handle) = self.thread.lock().take() {
                let _ = handle.join();
            }
        }
    }

    /// Process-wide (or standalone) shared Unix poller that monitors idle PTY FDs on a single
    /// background thread (`"term-pty-poller"`) using `libc::poll` + a wakeup pipe.
    #[derive(Clone)]
    pub struct IdlePtyPoller {
        inner: Arc<PollerInner>,
    }

    impl IdlePtyPoller {
        /// Returns the shared process-wide [`IdlePtyPoller`] singleton.
        pub fn global() -> &'static IdlePtyPoller {
            static GLOBAL: OnceLock<IdlePtyPoller> = OnceLock::new();
            GLOBAL.get_or_init(|| {
                IdlePtyPoller::new().expect("failed to initialize global IdlePtyPoller")
            })
        }

        /// Creates a new [`IdlePtyPoller`] backed by a dedicated `"term-pty-poller"` thread.
        /// Shuts down cleanly when the last clone is dropped.
        pub fn new() -> io::Result<Self> {
            let (wake_read, wake_write) = create_nonblocking_pipe()?;
            let shared = Arc::new(PollerShared {
                state: Mutex::new(PollerState {
                    entries: Vec::new(),
                    shutdown: false,
                }),
                wake_write,
                next_token: AtomicU64::new(1),
            });
            let shared_for_thread = Arc::clone(&shared);
            let handle = thread::Builder::new()
                .name("term-pty-poller".to_string())
                .spawn(move || poller_thread_main(shared_for_thread, wake_read))?;

            Ok(Self {
                inner: Arc::new(PollerInner {
                    shared,
                    thread: Mutex::new(Some(handle)),
                }),
            })
        }

        /// Allocates a unique [`PollerToken`] that can be reused across park/wake cycles.
        pub fn alloc_token(&self) -> PollerToken {
            PollerToken(self.inner.shared.next_token.fetch_add(1, Ordering::Relaxed))
        }

        /// Parks `fd` on the poller and invokes `on_ready` once `POLLIN` / `POLLHUP` / `POLLERR`
        /// is observed. Returns a token that can cancel the registration via [`Self::unregister`].
        pub fn park<F>(&self, fd: Arc<OwnedFd>, on_ready: F) -> PollerToken
        where
            F: FnOnce(PollReadiness) + Send + 'static,
        {
            let token = self.alloc_token();
            self.park_with_token(token, fd, on_ready);
            token
        }

        /// Parks `fd` under a pre-allocated [`PollerToken`]. Replaces any prior entry with the
        /// same token.
        pub fn park_with_token<F>(&self, token: PollerToken, fd: Arc<OwnedFd>, on_ready: F)
        where
            F: FnOnce(PollReadiness) + Send + 'static,
        {
            let entry = ParkedEntry {
                token,
                fd,
                on_ready: Box::new(on_ready),
            };
            {
                let mut state = self.inner.shared.state.lock();
                if state.shutdown {
                    return;
                }
                if let Some(pos) = state.entries.iter().position(|e| e.token == token) {
                    state.entries[pos] = entry;
                } else {
                    state.entries.push(entry);
                }
            }
            self.inner.shared.wake();
        }

        /// Removes a parked FD registration. Returns `true` if the token was currently parked.
        /// Guarantees `on_ready` will not be taken from the poller after this call returns,
        /// and the poller thread will release its cloned `Arc<OwnedFd>` after waking.
        pub fn unregister(&self, token: PollerToken) -> bool {
            let removed = {
                let mut state = self.inner.shared.state.lock();
                if let Some(pos) = state.entries.iter().position(|e| e.token == token) {
                    state.entries.swap_remove(pos);
                    true
                } else {
                    false
                }
            };
            if removed {
                self.inner.shared.wake();
            }
            removed
        }

        /// Number of currently parked FDs waiting on this poller.
        pub fn parked_count(&self) -> usize {
            self.inner.shared.state.lock().entries.len()
        }
    }

    fn create_nonblocking_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [-1 as libc::c_int; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        set_cloexec(read_fd.as_raw_fd())?;
        set_cloexec(write_fd.as_raw_fd())?;
        set_nonblocking(read_fd.as_raw_fd(), true)?;
        set_nonblocking(write_fd.as_raw_fd(), true)?;
        Ok((read_fd, write_fd))
    }

    fn drain_wake_pipe(wake_read: RawFd) {
        let mut scratch = [0u8; 64];
        loop {
            let n = unsafe {
                libc::read(
                    wake_read,
                    scratch.as_mut_ptr().cast::<libc::c_void>(),
                    scratch.len(),
                )
            };
            if n <= 0 {
                break;
            }
        }
    }

    fn poller_thread_main(shared: Arc<PollerShared>, wake_read: OwnedFd) {
        let mut pollfds: Vec<libc::pollfd> = Vec::with_capacity(32);
        let mut snapshot: Vec<(PollerToken, Arc<OwnedFd>)> = Vec::with_capacity(32);
        let mut ready_cbs: Vec<(Box<dyn FnOnce(PollReadiness) + Send>, PollReadiness)> =
            Vec::with_capacity(8);

        loop {
            pollfds.clear();
            snapshot.clear();
            ready_cbs.clear();

            pollfds.push(libc::pollfd {
                fd: wake_read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });

            {
                let state = shared.state.lock();
                if state.shutdown {
                    break;
                }
                for entry in &state.entries {
                    pollfds.push(libc::pollfd {
                        fd: entry.fd.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    });
                    // Hold a strong clone of `OwnedFd` across `libc::poll` so `close(2)`
                    // can never race with an active `poll(2)` syscall.
                    snapshot.push((entry.token, Arc::clone(&entry.fd)));
                }
            }

            let rc = unsafe { libc::poll(pollfds.as_mut_ptr(), pollfds.len() as libc::nfds_t, -1) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                thread::sleep(Duration::from_millis(1));
                continue;
            }

            if (pollfds[0].revents & libc::POLLIN) != 0 {
                drain_wake_pipe(wake_read.as_raw_fd());
            }

            if !snapshot.is_empty() {
                let mut state = shared.state.lock();
                for (idx, (token, _fd)) in snapshot.iter().enumerate() {
                    let revents = pollfds[idx + 1].revents;
                    let readiness = readiness_from_revents(revents);
                    if readiness.any()
                        && let Some(pos) = state.entries.iter().position(|e| e.token == *token)
                    {
                        let entry = state.entries.swap_remove(pos);
                        ready_cbs.push((entry.on_ready, readiness));
                    }
                }
            }

            // Release our `Arc<OwnedFd>` snapshot clones before running callbacks.
            snapshot.clear();

            for (cb, readiness) in ready_cbs.drain(..) {
                cb(readiness);
            }
        }
    }

    struct ActiveThreadGuard(Arc<AtomicUsize>);

    impl Drop for ActiveThreadGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    struct ManagedReaderSession {
        fd: Arc<OwnedFd>,
        poller: IdlePtyPoller,
        token: PollerToken,
        idle_timeout: Duration,
        batch_budget: Duration,
        cancelled: Arc<AtomicBool>,
        eof_sent: AtomicBool,
        active_threads: Arc<AtomicUsize>,
        on_chunk: Arc<dyn Fn(&[u8]) + Send + Sync>,
        on_eof: Arc<dyn Fn() + Send + Sync>,
    }

    impl ManagedReaderSession {
        fn fire_eof_once(&self) {
            if !self.eof_sent.swap(true, Ordering::AcqRel) {
                (self.on_eof)();
            }
        }
    }

    /// Handle for controlling and inspecting an auto-parking PTY reader session.
    pub struct ManagedPtyReaderHandle {
        poller: IdlePtyPoller,
        token: PollerToken,
        cancelled: Arc<AtomicBool>,
        active_threads: Arc<AtomicUsize>,
    }

    impl ManagedPtyReaderHandle {
        /// Stops the reader and unregisters its FD from [`IdlePtyPoller`].
        pub fn stop(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
            self.poller.unregister(self.token);
        }

        /// Number of active reader threads currently running for this PTY (0 when parked idle).
        pub fn active_threads(&self) -> usize {
            self.active_threads.load(Ordering::Acquire)
        }

        pub fn token(&self) -> PollerToken {
            self.token
        }
    }

    /// Starts a non-blocking 64 KiB refill-batching PTY reader that parks its FD on `poller`
    /// after `idle_timeout` of silence and re-spawns on demand when data or hangup arrives.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_managed_pty_reader<FChunk, FEof>(
        fd: Arc<OwnedFd>,
        poller: IdlePtyPoller,
        token: PollerToken,
        cancelled: Arc<AtomicBool>,
        idle_timeout: Duration,
        batch_budget: Duration,
        on_chunk: FChunk,
        on_eof: FEof,
    ) -> io::Result<ManagedPtyReaderHandle>
    where
        FChunk: Fn(&[u8]) + Send + Sync + 'static,
        FEof: Fn() + Send + Sync + 'static,
    {
        set_nonblocking(fd.as_raw_fd(), true)?;
        let active_threads = Arc::new(AtomicUsize::new(0));
        let session = Arc::new(ManagedReaderSession {
            fd,
            poller: poller.clone(),
            token,
            idle_timeout,
            batch_budget,
            cancelled: Arc::clone(&cancelled),
            eof_sent: AtomicBool::new(false),
            active_threads: Arc::clone(&active_threads),
            on_chunk: Arc::new(on_chunk),
            on_eof: Arc::new(on_eof),
        });

        spawn_active_reader_thread(session)?;

        Ok(ManagedPtyReaderHandle {
            poller,
            token,
            cancelled,
            active_threads,
        })
    }

    fn spawn_active_reader_thread(session: Arc<ManagedReaderSession>) -> io::Result<()> {
        if session.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        session.active_threads.fetch_add(1, Ordering::AcqRel);
        let session_for_thread = Arc::clone(&session);
        match thread::Builder::new()
            .name("pane-pty-reader".to_string())
            .spawn(move || active_reader_loop(session_for_thread))
        {
            Ok(_) => Ok(()),
            Err(err) => {
                session.active_threads.fetch_sub(1, Ordering::AcqRel);
                Err(err)
            }
        }
    }

    fn active_reader_loop(session: Arc<ManagedReaderSession>) {
        let _guard = ActiveThreadGuard(Arc::clone(&session.active_threads));
        let Ok(mut reader) = PtyBatchReader::with_config(
            Arc::clone(&session.fd),
            PTY_BATCH_BYTES,
            session.batch_budget,
        ) else {
            if !session.cancelled.load(Ordering::Acquire) {
                session.fire_eof_once();
            }
            return;
        };

        let mut last_activity = Instant::now();

        loop {
            if session.cancelled.load(Ordering::Acquire) {
                return;
            }

            match reader.drain() {
                Ok(DrainStatus::Data(n)) => {
                    last_activity = Instant::now();
                    (session.on_chunk)(reader.slice(n));
                }
                Ok(DrainStatus::Eof) => {
                    if !session.cancelled.load(Ordering::Acquire) {
                        session.fire_eof_once();
                    }
                    return;
                }
                Ok(DrainStatus::WouldBlock) => {
                    let elapsed = last_activity.elapsed();
                    if elapsed >= session.idle_timeout {
                        // Park onto the shared IdlePtyPoller and exit this reader thread.
                        let wake_session = Arc::clone(&session);
                        session.poller.park_with_token(
                            session.token,
                            Arc::clone(&session.fd),
                            move |_readiness| {
                                if wake_session.cancelled.load(Ordering::Acquire) {
                                    return;
                                }
                                // Always spawn the active reader even on POLLHUP so any final
                                // buffered bytes in the kernel PTY are drained before EOF.
                                if spawn_active_reader_thread(Arc::clone(&wake_session)).is_err()
                                    && !wake_session.cancelled.load(Ordering::Acquire)
                                {
                                    wake_session.fire_eof_once();
                                }
                            },
                        );
                        // Dekker SeqCst check: if `stop()` raced ahead of `park_with_token`,
                        // immediately unregister so the FD is never left parked after drop.
                        if session.cancelled.load(Ordering::SeqCst) {
                            session.poller.unregister(session.token);
                        }
                        return;
                    }

                    let remaining = session.idle_timeout.saturating_sub(elapsed);
                    let wait = remaining.min(Duration::from_millis(200));
                    match reader.poll_readable(wait) {
                        Ok(_) => {}
                        Err(_) => {
                            if !session.cancelled.load(Ordering::Acquire) {
                                session.fire_eof_once();
                            }
                            return;
                        }
                    }
                }
                Err(_) => {
                    if !session.cancelled.load(Ordering::Acquire) {
                        session.fire_eof_once();
                    }
                    return;
                }
            }
        }
    }
}

#[cfg(unix)]
pub use unix_impl::{
    IdlePtyPoller, ManagedPtyReaderHandle, NonBlockingSafeWriter, PtyBatchReader,
    drain_pty_already_nonblocking, drain_pty_nonblocking, drain_pty_nonblocking_with_budget,
    dup_cloexec, poll_fd_readable, set_cloexec, set_nonblocking, spawn_managed_pty_reader,
};

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::{Duration, Instant};

    fn make_pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [-1 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let r = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let w = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        set_cloexec(r.as_raw_fd()).unwrap();
        set_cloexec(w.as_raw_fd()).unwrap();
        (r, w)
    }

    #[test]
    fn nonblocking_batch_drains_64kib_across_1kib_refills() {
        let (r, w) = make_pipe();
        let reader_fd = Arc::new(r);
        let mut batch_reader = PtyBatchReader::new(Arc::clone(&reader_fd)).unwrap();

        // Simulate macOS 1 KiB kernel PTY refills: 64 chunks x 1024 bytes = 64 KiB.
        const TOTAL_BYTES: usize = PTY_BATCH_BYTES;
        let expected: Vec<u8> = (0..TOTAL_BYTES).map(|i| ((i * 31 + 7) & 0xff) as u8).collect();
        let expected_producer = expected.clone();

        let producer = thread::spawn(move || {
            let mut file = std::fs::File::from(w);
            for chunk in expected_producer.chunks(PTY_SATURATED_BYTES) {
                file.write_all(chunk).unwrap();
                // Yield briefly between 1 KiB writes to exercise EAGAIN refill retries.
                thread::yield_now();
            }
        });

        let mut received = Vec::with_capacity(TOTAL_BYTES);
        let mut max_single_batch = 0usize;
        let deadline = Instant::now() + Duration::from_secs(5);
        while received.len() < TOTAL_BYTES {
            assert!(Instant::now() < deadline, "timed out draining pipe");
            match batch_reader.drain().unwrap() {
                DrainStatus::Data(n) => {
                    max_single_batch = max_single_batch.max(n);
                    received.extend_from_slice(batch_reader.slice(n));
                }
                DrainStatus::WouldBlock => {
                    let _ = batch_reader.poll_readable(Duration::from_millis(20));
                }
                DrainStatus::Eof => break,
            }
        }
        producer.join().unwrap();

        assert_eq!(received.len(), TOTAL_BYTES);
        assert_eq!(received, expected);
        assert!(
            max_single_batch > PTY_SATURATED_BYTES,
            "expected batching > 1 KiB per drain, got max_single_batch={max_single_batch}"
        );
        // After writer closed and all bytes drained, next drain must observe Eof.
        assert_eq!(batch_reader.drain().unwrap(), DrainStatus::Eof);
    }

    #[test]
    fn nonblocking_drain_returns_immediately_on_short_read_and_would_block() {
        let (r, w) = make_pipe();
        let mut buf = vec![0u8; PTY_BATCH_BYTES];

        assert_eq!(
            drain_pty_nonblocking(r.as_raw_fd(), &mut buf).unwrap(),
            DrainStatus::WouldBlock
        );

        let mut writer = std::fs::File::from(w);
        writer.write_all(b"short-prompt> ").unwrap();

        let started = Instant::now();
        let status = drain_pty_nonblocking(r.as_raw_fd(), &mut buf).unwrap();
        let elapsed = started.elapsed();

        assert_eq!(status, DrainStatus::Data(14));
        assert_eq!(&buf[..14], b"short-prompt> ");
        // Non-saturated reads must not burn the 3ms refill budget.
        assert!(
            elapsed < Duration::from_millis(50),
            "short read took too long: {elapsed:?}"
        );
        drop(writer);
        assert_eq!(
            drain_pty_nonblocking(r.as_raw_fd(), &mut buf).unwrap(),
            DrainStatus::Eof
        );
    }

    #[test]
    fn idle_poller_wakes_on_pollin_and_hangup() {
        let poller = IdlePtyPoller::new().unwrap();
        let (r, w) = make_pipe();
        let r_fd = Arc::new(r);

        let (tx, rx) = mpsc::channel();
        let _token = poller.park(Arc::clone(&r_fd), move |readiness| {
            let _ = tx.send(readiness);
        });
        assert_eq!(poller.parked_count(), 1);

        let mut writer = std::fs::File::from(w);
        writer.write_all(b"wake").unwrap();

        let readiness = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(readiness.readable);
        assert_eq!(poller.parked_count(), 0);

        // Drain the bytes, park again, and verify hangup wakes the poller.
        let mut buf = [0u8; 16];
        assert_eq!(
            drain_pty_nonblocking(r_fd.as_raw_fd(), &mut buf).unwrap(),
            DrainStatus::Data(4)
        );
        let (tx2, rx2) = mpsc::channel();
        let _token2 = poller.park(Arc::clone(&r_fd), move |readiness| {
            let _ = tx2.send(readiness);
        });
        drop(writer);
        let readiness2 = rx2.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(readiness2.hangup || readiness2.readable);
        assert_eq!(poller.parked_count(), 0);
    }

    #[test]
    fn idle_poller_unregister_releases_fd_without_firing() {
        let poller = IdlePtyPoller::new().unwrap();
        let (r, w) = make_pipe();
        let r_fd = Arc::new(r);

        let fired = Arc::new(AtomicBool::new(false));
        let fired_cb = Arc::clone(&fired);
        let token = poller.park(Arc::clone(&r_fd), move |_| {
            fired_cb.store(true, Ordering::SeqCst);
        });
        assert_eq!(poller.parked_count(), 1);
        assert!(poller.unregister(token));
        assert_eq!(poller.parked_count(), 0);
        assert!(!poller.unregister(token));

        let mut writer = std::fs::File::from(w);
        writer.write_all(b"should-not-wake").unwrap();
        thread::sleep(Duration::from_millis(50));
        assert!(!fired.load(Ordering::SeqCst));
    }

    #[test]
    fn managed_reader_parks_zero_threads_when_idle_and_wakes_on_data() {
        let poller = IdlePtyPoller::new().unwrap();
        let (r, w) = make_pipe();
        let r_fd = Arc::new(r);
        let token = poller.alloc_token();
        let cancelled = Arc::new(AtomicBool::new(false));

        let (chunk_tx, chunk_rx) = mpsc::channel::<Vec<u8>>();
        let eof_count = Arc::new(AtomicUsize::new(0));
        let eof_count_cb = Arc::clone(&eof_count);

        let handle = spawn_managed_pty_reader(
            Arc::clone(&r_fd),
            poller.clone(),
            token,
            Arc::clone(&cancelled),
            Duration::from_millis(60),
            PTY_BATCH_BUDGET,
            move |chunk| {
                let _ = chunk_tx.send(chunk.to_vec());
            },
            move || {
                eof_count_cb.fetch_add(1, Ordering::SeqCst);
            },
        )
        .unwrap();

        let mut writer = std::fs::File::from(w);
        writer.write_all(b"first-burst").unwrap();
        assert_eq!(
            chunk_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"first-burst"
        );

        // Wait for the reader to go idle, park on IdlePtyPoller, and exit its thread.
        let park_deadline = Instant::now() + Duration::from_secs(2);
        while !(handle.active_threads() == 0 && poller.parked_count() == 1) {
            assert!(
                Instant::now() < park_deadline,
                "reader did not park idle (active={}, parked={})",
                handle.active_threads(),
                poller.parked_count()
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(handle.active_threads(), 0);
        assert_eq!(poller.parked_count(), 1);

        // Writing new data must wake the poller and re-spawn the reader on demand.
        writer.write_all(b"second-burst").unwrap();
        assert_eq!(
            chunk_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"second-burst"
        );

        // Closing the writer must drain and fire on_eof exactly once.
        drop(writer);
        let eof_deadline = Instant::now() + Duration::from_secs(2);
        while eof_count.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < eof_deadline, "timed out waiting for EOF");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(eof_count.load(Ordering::SeqCst), 1);
        handle.stop();
    }
}
