//! Wire protocol, bounded 1 MiB delta replay ring, and `THIB0001` compressed
//! hibernation snapshot format for the TermEmu per-user session daemon.

use crate::split_tree::PaneId;
use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum allowed length of a single JSON frame payload (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum bytes retained per pane in the delta replay ring buffer (1 MiB).
pub const REPLAY_CAP_BYTES: usize = 1024 * 1024;

/// Maximum delta replay payload considered cheaper than sending a full snapshot (64 KiB).
pub const CHEAP_REPLAY_BYTES: usize = 64 * 1024;

/// Leading magic bytes of a compressed TermEmu hibernation snapshot file.
pub const HIBERNATION_MAGIC: &[u8; 8] = b"THIB0001";

/// Trailing magic bytes of the `THIB0001` chunk offset index footer.
const HIBERNATION_FOOTER_MAGIC: &[u8; 8] = b"THIBIDX1";

/// Number of scrollback lines stored per independently compressed chunk on disk
/// so tail pagination can decompress only the trailing chunks it touches.
pub const HIBERNATION_SCROLLBACK_CHUNK_LINES: usize = 256;

/// Size in bytes of the fixed footer trailer: `index_offset(8) + chunk_count(4) + magic(8)`.
const HIBERNATION_TRAILER_BYTES: u64 = 20;

/// Size in bytes of a single chunk index record: `offset(8) + compressed_len(4) + line_count(4)`.
const HIBERNATION_INDEX_ENTRY_BYTES: usize = 16;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Summary metadata describing a daemon-managed terminal pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonPaneMeta {
    pub pane_id: PaneId,
    pub cwd: PathBuf,
    pub shell: String,
    pub cols: u16,
    pub rows: u16,
    pub scrollback_lines: usize,
    #[serde(default)]
    pub title: Option<String>,
    pub epoch: u64,
    pub seq: u64,
    #[serde(default)]
    pub hibernated: bool,
    #[serde(default)]
    pub exited: bool,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub attached_clients: usize,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub last_activity_ms: u64,
}

/// Client-to-daemon framed request messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonRequest {
    Ping,
    ListPanes,
    SpawnPane {
        pane_id: PaneId,
        cwd: PathBuf,
        #[serde(default)]
        shell: Option<String>,
        cols: u16,
        rows: u16,
        scrollback_lines: usize,
    },
    AttachPane {
        pane_id: PaneId,
        #[serde(default)]
        have_seq: Option<u64>,
        #[serde(default)]
        epoch: Option<u64>,
    },
    DetachPane {
        pane_id: PaneId,
    },
    WriteInput {
        pane_id: PaneId,
        data_b64: String,
    },
    ResizePane {
        pane_id: PaneId,
        cols: u16,
        rows: u16,
    },
    FetchHistoryPage {
        pane_id: PaneId,
        before_line: i64,
        max_bytes: usize,
    },
    HibernatePane {
        pane_id: PaneId,
    },
    WakePane {
        pane_id: PaneId,
    },
    KillPane {
        pane_id: PaneId,
    },
    PrepareUpgrade {
        successor_socket: PathBuf,
    },
    Shutdown,
}

/// Daemon-to-client framed response and asynchronous event messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonResponse {
    Pong {
        pid: u32,
        version: String,
        uptime_secs: u64,
    },
    PaneList {
        panes: Vec<DaemonPaneMeta>,
    },
    Spawned {
        pane: DaemonPaneMeta,
    },
    AttachReplay {
        pane_id: PaneId,
        epoch: u64,
        from_seq: u64,
        to_seq: u64,
        chunks_b64: Vec<String>,
    },
    AttachSnapshot {
        pane_id: PaneId,
        epoch: u64,
        seq: u64,
        screen_bytes_b64: String,
        hibernated: bool,
    },
    OutputDelta {
        pane_id: PaneId,
        seq: u64,
        data_b64: String,
    },
    HistoryPage {
        pane_id: PaneId,
        lines: Vec<String>,
        next_before: Option<i64>,
    },
    Ok,
    Error {
        message: String,
    },
}

/// Writes a length-prefixed JSON frame (`u32` big-endian byte length + UTF-8 JSON payload).
pub fn write_frame<W: Write, T: Serialize>(w: &mut W, msg: &T) -> Result<()> {
    let payload = serde_json::to_vec(msg).context("failed to serialize daemon frame")?;
    if payload.len() > MAX_FRAME_BYTES {
        bail!(
            "daemon frame payload size {} exceeds MAX_FRAME_BYTES ({})",
            payload.len(),
            MAX_FRAME_BYTES
        );
    }
    let len_u32 = u32::try_from(payload.len()).context("frame length overflows u32")?;
    w.write_all(&len_u32.to_be_bytes())
        .context("failed to write frame length header")?;
    w.write_all(&payload)
        .context("failed to write frame payload")?;
    w.flush().context("failed to flush frame writer")?;
    Ok(())
}

/// Reads a single length-prefixed JSON frame from `r`.
pub fn read_frame<R: Read, T: DeserializeOwned>(r: &mut R) -> Result<T> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)
        .context("failed to read frame length header")?;
    decode_frame_body(r, len_buf)
}

/// Reads a length-prefixed JSON frame, returning `Ok(None)` if `r` hits a clean EOF
/// right on a frame boundary (0 header bytes available).
pub fn try_read_frame<R: Read, T: DeserializeOwned>(r: &mut R) -> Result<Option<T>> {
    let mut len_buf = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        match r.read(&mut len_buf[read..]) {
            Ok(0) => {
                if read == 0 {
                    return Ok(None);
                }
                bail!("unexpected EOF mid frame header ({read}/4 bytes)");
            }
            Ok(n) => read += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err).context("failed to read frame length header"),
        }
    }
    decode_frame_body(r, len_buf).map(Some)
}

fn decode_frame_body<R: Read, T: DeserializeOwned>(r: &mut R, len_buf: [u8; 4]) -> Result<T> {
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 {
        bail!("received empty zero-length daemon frame");
    }
    if len > MAX_FRAME_BYTES {
        bail!(
            "daemon frame length {} exceeds MAX_FRAME_BYTES ({})",
            len,
            MAX_FRAME_BYTES
        );
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)
        .with_context(|| format!("failed to read {len}-byte daemon frame payload"))?;
    serde_json::from_slice(&payload).context("failed to deserialize daemon frame JSON")
}

// ============================================================================
// Bounded 1 MiB Delta Replay Ring Buffer
// ============================================================================

/// Bounded per-pane output ring buffer retaining up to `REPLAY_CAP_BYTES` (1 MiB)
/// of raw PTY output chunks indexed by monotonically increasing sequence numbers.
#[derive(Debug, Clone)]
pub struct ReplayRing {
    entries: VecDeque<(u64, Vec<u8>)>,
    total_bytes: usize,
    cap_bytes: usize,
    cheap_replay_bytes: usize,
    next_seq: u64,
    evicted_through_seq: u64,
}

impl Default for ReplayRing {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayRing {
    /// Creates a replay ring with the standard 1 MiB cap and 64 KiB cheap-replay cutoff.
    pub fn new() -> Self {
        Self::with_limits(REPLAY_CAP_BYTES, CHEAP_REPLAY_BYTES)
    }

    /// Creates a replay ring with explicit byte bounds (useful for tests).
    pub fn with_limits(cap_bytes: usize, cheap_replay_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            total_bytes: 0,
            cap_bytes: cap_bytes.max(1),
            cheap_replay_bytes,
            next_seq: 1,
            evicted_through_seq: 0,
        }
    }

    /// Appends a raw output chunk and returns its assigned sequence number.
    /// Empty chunks are ignored and return the current `latest_seq()`.
    pub fn push(&mut self, bytes: Vec<u8>) -> u64 {
        if bytes.is_empty() {
            return self.latest_seq();
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);

        if bytes.len() > self.cap_bytes {
            // A single chunk larger than the entire ring forces eviction through `seq`.
            self.entries.clear();
            self.total_bytes = 0;
            self.evicted_through_seq = seq;
            return seq;
        }

        while self.total_bytes.saturating_add(bytes.len()) > self.cap_bytes {
            if let Some((evicted_seq, evicted_bytes)) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted_bytes.len());
                self.evicted_through_seq = evicted_seq;
            } else {
                break;
            }
        }

        self.total_bytes += bytes.len();
        self.entries.push_back((seq, bytes));
        seq
    }

    /// Returns the most recently assigned sequence number (`0` if no chunks have been pushed).
    pub fn latest_seq(&self) -> u64 {
        self.next_seq.saturating_sub(1)
    }

    /// Returns the oldest sequence number currently retained in the ring, if any.
    pub fn oldest_seq(&self) -> Option<u64> {
        self.entries.front().map(|(seq, _)| *seq)
    }

    /// Returns the total retained payload bytes currently stored in the ring.
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Returns the number of chunks currently retained in the ring.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no chunks are currently stored in the ring.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Clears all buffered chunks and marks all previously seen sequences as evicted
    /// (used when hibernating a pane to immediately reclaim ring memory).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
        self.evicted_through_seq = self.latest_seq();
    }

    /// Returns `Some((latest_seq, chunks))` if and only if every chunk strictly after
    /// `have_seq` is still present in the ring AND the sum of their byte lengths is
    /// `<= cheap_replay_bytes` (64 KiB by default). Otherwise returns `None`, signaling
    /// that the attaching client should receive a full `AttachSnapshot`.
    pub fn delta_since(&self, have_seq: u64) -> Option<(u64, Vec<&[u8]>)> {
        let latest = self.latest_seq();
        if have_seq > latest {
            return None;
        }
        if have_seq == latest {
            return Some((latest, Vec::new()));
        }
        if have_seq < self.evicted_through_seq {
            return None;
        }

        let mut expected_seq = have_seq.checked_add(1)?;
        let mut replay_bytes = 0usize;
        let mut chunks = Vec::new();

        for (seq, bytes) in &self.entries {
            if *seq <= have_seq {
                continue;
            }
            if *seq != expected_seq {
                return None;
            }
            replay_bytes = replay_bytes.saturating_add(bytes.len());
            if replay_bytes > self.cheap_replay_bytes {
                return None;
            }
            chunks.push(bytes.as_slice());
            expected_seq = expected_seq.checked_add(1)?;
        }

        if expected_seq.saturating_sub(1) != latest {
            return None;
        }
        Some((latest, chunks))
    }
}

// ============================================================================
// `THIB0001` Compressed Disk Hibernation Snapshot Format
// ============================================================================

/// Complete pane state captured when hibernating a pane to disk (`THIB0001`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HibernationSnapshot {
    pub pane_id: PaneId,
    pub cwd: PathBuf,
    pub shell: String,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub title: Option<String>,
    pub screen_text: String,
    pub scrollback_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HibernationHeaderPayload {
    pane_id: PaneId,
    cwd: PathBuf,
    shell: String,
    cols: u16,
    rows: u16,
    #[serde(default)]
    title: Option<String>,
    screen_text: String,
    total_scrollback_lines: usize,
    chunk_count: u32,
}

#[derive(Debug, Clone, Copy)]
struct ChunkIndexEntry {
    offset: u64,
    compressed_len: u32,
    line_count: u32,
}

fn zlib_compress(raw: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder
        .write_all(raw)
        .context("failed to zlib-compress snapshot payload")?;
    encoder
        .finish()
        .context("failed to finish zlib stream for snapshot")
}

fn zlib_decompress(compressed: &[u8]) -> Result<Vec<u8>> {
    let mut decoder = ZlibDecoder::new(compressed);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .context("failed to zlib-decompress snapshot payload")?;
    Ok(out)
}

/// Atomically writes a `THIB0001` compressed hibernation snapshot to `path`
/// via a sibling temporary file + `0600` Unix permissions + atomic `rename`.
///
/// Binary layout:
/// - `[0..8]`: Magic `b"THIB0001"`
/// - `[8..12]`: Big-endian `u32` compressed header length
/// - `[12..12+header_len]`: Zlib-compressed JSON `HibernationHeaderPayload`
/// - `chunk_count` independently zlib-compressed scrollback chunks (`Vec<String>`)
/// - Chunk offset table (`chunk_count * 16` bytes: `offset: u64`, `compressed_len: u32`, `line_count: u32`)
/// - Fixed 20-byte trailer: `index_offset: u64`, `chunk_count: u32`, `b"THIBIDX1"`
pub fn write_hibernation_snapshot(path: &Path, snap: &HibernationSnapshot) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create hibernation directory {}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let chunks: Vec<&[String]> = snap
        .scrollback_lines
        .chunks(HIBERNATION_SCROLLBACK_CHUNK_LINES)
        .collect();
    let chunk_count = u32::try_from(chunks.len()).context("too many scrollback chunks")?;

    let header_payload = HibernationHeaderPayload {
        pane_id: snap.pane_id,
        cwd: snap.cwd.clone(),
        shell: snap.shell.clone(),
        cols: snap.cols,
        rows: snap.rows,
        title: snap.title.clone(),
        screen_text: snap.screen_text.clone(),
        total_scrollback_lines: snap.scrollback_lines.len(),
        chunk_count,
    };
    let header_json =
        serde_json::to_vec(&header_payload).context("failed to serialize hibernation header")?;
    let header_compressed = zlib_compress(&header_json)?;
    let header_len_u32 =
        u32::try_from(header_compressed.len()).context("hibernation header too large")?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("snapshot.thib");
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    let write_res = (|| -> Result<()> {
        let mut file = create_private_file(&tmp_path)?;
        let mut offset = 0u64;

        file.write_all(HIBERNATION_MAGIC)?;
        offset += HIBERNATION_MAGIC.len() as u64;

        file.write_all(&header_len_u32.to_be_bytes())?;
        offset += 4;

        file.write_all(&header_compressed)?;
        offset += header_compressed.len() as u64;

        let mut index = Vec::with_capacity(chunks.len());
        for chunk in &chunks {
            let chunk_json =
                serde_json::to_vec(chunk).context("failed to serialize scrollback chunk")?;
            let chunk_compressed = zlib_compress(&chunk_json)?;
            let compressed_len =
                u32::try_from(chunk_compressed.len()).context("scrollback chunk too large")?;
            let line_count =
                u32::try_from(chunk.len()).context("scrollback chunk line count overflow")?;

            file.write_all(&chunk_compressed)?;
            index.push(ChunkIndexEntry {
                offset,
                compressed_len,
                line_count,
            });
            offset += chunk_compressed.len() as u64;
        }

        let index_offset = offset;
        for entry in &index {
            file.write_all(&entry.offset.to_be_bytes())?;
            file.write_all(&entry.compressed_len.to_be_bytes())?;
            file.write_all(&entry.line_count.to_be_bytes())?;
        }

        file.write_all(&index_offset.to_be_bytes())?;
        file.write_all(&chunk_count.to_be_bytes())?;
        file.write_all(HIBERNATION_FOOTER_MAGIC)?;
        file.flush()?;
        file.sync_all()?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))
                .with_context(|| format!("failed to chmod 0600 {}", tmp_path.display()))?;
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    fs::rename(&tmp_path, path).with_context(|| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "failed to atomically rename {} -> {}",
            tmp_path.display(),
            path.display()
        )
    })?;
    Ok(())
}

fn create_private_file(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .with_context(|| format!("failed to create temp snapshot file {}", path.display()))
}

/// Reads and decompresses a full `THIB0001` hibernation snapshot from disk.
pub fn read_hibernation_snapshot(path: &Path) -> Result<HibernationSnapshot> {
    let mut file =
        File::open(path).with_context(|| format!("failed to open snapshot {}", path.display()))?;
    let header = read_hibernation_header(&mut file)?;
    let index = read_hibernation_chunk_index(&mut file)?;

    if index.len() != header.chunk_count as usize {
        bail!(
            "corrupt THIB0001 snapshot: header chunk_count {} != footer {}",
            header.chunk_count,
            index.len()
        );
    }

    let mut scrollback_lines = Vec::with_capacity(header.total_scrollback_lines);
    for entry in &index {
        let mut lines = read_hibernation_chunk(&mut file, *entry)?;
        scrollback_lines.append(&mut lines);
    }

    Ok(HibernationSnapshot {
        pane_id: header.pane_id,
        cwd: header.cwd,
        shell: header.shell,
        cols: header.cols,
        rows: header.rows,
        title: header.title,
        screen_text: header.screen_text,
        scrollback_lines,
    })
}

/// Reads a single page of scrollback history directly from a `THIB0001` snapshot on disk,
/// decompressing only the scrollback chunk(s) overlapping the requested range.
///
/// Indexing follows TermEmu `abs_line` semantics: scrollback lines sit at `[-total .. 0)`,
/// where `-1` is the newest scrollback line right above screen row `0`. Passing
/// `before_line >= 0` fetches the newest page.
pub fn read_hibernation_history_page(
    path: &Path,
    before_line: i64,
    max_bytes: usize,
) -> Result<(Vec<String>, Option<i64>)> {
    let mut file =
        File::open(path).with_context(|| format!("failed to open snapshot {}", path.display()))?;
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic)
        .context("failed to read THIB0001 magic")?;
    if &magic != HIBERNATION_MAGIC {
        bail!("invalid hibernation snapshot magic: expected THIB0001");
    }

    let index = read_hibernation_chunk_index(&mut file)?;
    let total: usize = index.iter().map(|e| e.line_count as usize).sum();
    if total == 0 {
        return Ok((Vec::new(), None));
    }

    let end_idx = history_end_index(total, before_line);
    if end_idx == 0 {
        return Ok((Vec::new(), None));
    }

    // Build chunk line ranges [start..end) and walk backward from end_idx.
    let mut ranges = Vec::with_capacity(index.len());
    let mut cursor = 0usize;
    for entry in &index {
        let len = entry.line_count as usize;
        ranges.push((cursor, cursor + len, *entry));
        cursor += len;
    }

    let mut collected_rev: Vec<String> = Vec::new();
    let mut bytes_used = 0usize;
    let mut start_idx = end_idx;

    for &(chunk_start, chunk_end, entry) in ranges.iter().rev() {
        if chunk_start >= end_idx {
            continue;
        }
        let chunk_lines = read_hibernation_chunk(&mut file, entry)?;
        let slice_end = end_idx.min(chunk_end) - chunk_start;
        let mut reached_limit = false;

        for line in chunk_lines[..slice_end].iter().rev() {
            let line_cost = line.len().saturating_add(1);
            if !collected_rev.is_empty() && bytes_used.saturating_add(line_cost) > max_bytes {
                reached_limit = true;
                break;
            }
            bytes_used = bytes_used.saturating_add(line_cost);
            collected_rev.push(line.clone());
            start_idx -= 1;
        }

        if reached_limit || start_idx == 0 {
            break;
        }
    }

    collected_rev.reverse();
    let next_before = if start_idx == 0 {
        None
    } else {
        Some(start_idx as i64 - total as i64)
    };
    Ok((collected_rev, next_before))
}

/// Paginates an in-memory chronological slice of scrollback lines (`oldest..newest`)
/// using the same `before_line` (`abs_line`) contract as [`read_hibernation_history_page`].
pub fn paginate_scrollback_slice(
    all_lines: &[String],
    before_line: i64,
    max_bytes: usize,
) -> (Vec<String>, Option<i64>) {
    let total = all_lines.len();
    if total == 0 {
        return (Vec::new(), None);
    }
    let end_idx = history_end_index(total, before_line);
    if end_idx == 0 {
        return (Vec::new(), None);
    }

    let mut start_idx = end_idx;
    let mut bytes_used = 0usize;
    for line in all_lines[..end_idx].iter().rev() {
        let line_cost = line.len().saturating_add(1);
        if start_idx < end_idx && bytes_used.saturating_add(line_cost) > max_bytes {
            break;
        }
        bytes_used = bytes_used.saturating_add(line_cost);
        start_idx -= 1;
    }

    let next_before = if start_idx == 0 {
        None
    } else {
        Some(start_idx as i64 - total as i64)
    };
    (all_lines[start_idx..end_idx].to_vec(), next_before)
}

fn history_end_index(total: usize, before_line: i64) -> usize {
    if before_line >= 0 {
        total
    } else {
        (total as i64 + before_line).clamp(0, total as i64) as usize
    }
}

fn read_hibernation_header(file: &mut File) -> Result<HibernationHeaderPayload> {
    file.seek(SeekFrom::Start(0))?;
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic)
        .context("failed to read hibernation snapshot magic")?;
    if &magic != HIBERNATION_MAGIC {
        bail!("invalid hibernation snapshot magic: expected THIB0001");
    }

    let mut len_buf = [0u8; 4];
    file.read_exact(&mut len_buf)
        .context("failed to read hibernation header length")?;
    let header_len = u32::from_be_bytes(len_buf) as usize;
    if header_len == 0 || header_len > MAX_FRAME_BYTES {
        bail!("invalid hibernation header length: {header_len}");
    }

    let mut compressed = vec![0u8; header_len];
    file.read_exact(&mut compressed)
        .context("failed to read compressed hibernation header")?;
    let raw = zlib_decompress(&compressed)?;
    serde_json::from_slice(&raw).context("failed to deserialize hibernation header JSON")
}

fn read_hibernation_chunk_index(file: &mut File) -> Result<Vec<ChunkIndexEntry>> {
    let file_len = file.metadata()?.len();
    if file_len < HIBERNATION_MAGIC.len() as u64 + 4 + HIBERNATION_TRAILER_BYTES {
        bail!("hibernation snapshot file too short ({file_len} bytes)");
    }

    file.seek(SeekFrom::End(-(HIBERNATION_TRAILER_BYTES as i64)))?;
    let mut trailer = [0u8; HIBERNATION_TRAILER_BYTES as usize];
    file.read_exact(&mut trailer)
        .context("failed to read hibernation footer trailer")?;
    if &trailer[12..20] != HIBERNATION_FOOTER_MAGIC {
        bail!("invalid hibernation snapshot footer magic");
    }

    let index_offset = u64::from_be_bytes(trailer[0..8].try_into().unwrap());
    let chunk_count = u32::from_be_bytes(trailer[8..12].try_into().unwrap()) as usize;
    let expected_index_bytes = (chunk_count as u64)
        .checked_mul(HIBERNATION_INDEX_ENTRY_BYTES as u64)
        .context("hibernation chunk index size overflow")?;
    let trailer_start = file_len - HIBERNATION_TRAILER_BYTES;
    if index_offset
        .checked_add(expected_index_bytes)
        .is_none_or(|end| end != trailer_start)
    {
        bail!("corrupt hibernation snapshot chunk index bounds");
    }

    file.seek(SeekFrom::Start(index_offset))?;
    let mut raw_index = vec![0u8; expected_index_bytes as usize];
    file.read_exact(&mut raw_index)
        .context("failed to read hibernation chunk index table")?;

    let mut entries = Vec::with_capacity(chunk_count);
    for slot in raw_index.as_chunks::<HIBERNATION_INDEX_ENTRY_BYTES>().0 {
        let offset = u64::from_be_bytes(slot[0..8].try_into().unwrap());
        let compressed_len = u32::from_be_bytes(slot[8..12].try_into().unwrap());
        let line_count = u32::from_be_bytes(slot[12..16].try_into().unwrap());
        if offset
            .checked_add(compressed_len as u64)
            .is_none_or(|end| end > index_offset)
        {
            bail!("corrupt hibernation chunk offset out of bounds");
        }
        entries.push(ChunkIndexEntry {
            offset,
            compressed_len,
            line_count,
        });
    }
    Ok(entries)
}

fn read_hibernation_chunk(file: &mut File, entry: ChunkIndexEntry) -> Result<Vec<String>> {
    if entry.compressed_len as usize > MAX_FRAME_BYTES {
        bail!("hibernation scrollback chunk exceeds MAX_FRAME_BYTES");
    }
    file.seek(SeekFrom::Start(entry.offset))?;
    let mut compressed = vec![0u8; entry.compressed_len as usize];
    file.read_exact(&mut compressed)
        .context("failed to read compressed scrollback chunk")?;
    let raw = zlib_decompress(&compressed)?;
    let lines: Vec<String> =
        serde_json::from_slice(&raw).context("failed to deserialize scrollback chunk")?;
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_roundtrip_requests_and_responses() {
        let pane_id = PaneId::new();
        let reqs = vec![
            DaemonRequest::Ping,
            DaemonRequest::ListPanes,
            DaemonRequest::SpawnPane {
                pane_id,
                cwd: PathBuf::from("/tmp/project"),
                shell: Some("/bin/zsh".to_string()),
                cols: 120,
                rows: 40,
                scrollback_lines: 10_000,
            },
            DaemonRequest::AttachPane {
                pane_id,
                have_seq: Some(42),
                epoch: Some(2),
            },
            DaemonRequest::DetachPane { pane_id },
            DaemonRequest::WriteInput {
                pane_id,
                data_b64: "bHMK".to_string(),
            },
            DaemonRequest::ResizePane {
                pane_id,
                cols: 140,
                rows: 50,
            },
            DaemonRequest::FetchHistoryPage {
                pane_id,
                before_line: -120,
                max_bytes: 32 * 1024,
            },
            DaemonRequest::HibernatePane { pane_id },
            DaemonRequest::WakePane { pane_id },
            DaemonRequest::KillPane { pane_id },
            DaemonRequest::PrepareUpgrade {
                successor_socket: PathBuf::from("/tmp/next.sock"),
            },
            DaemonRequest::Shutdown,
        ];

        let mut wire = Vec::new();
        for req in &reqs {
            write_frame(&mut wire, req).unwrap();
        }
        let mut cursor = Cursor::new(wire);
        for expected in &reqs {
            let decoded: DaemonRequest = read_frame(&mut cursor).unwrap();
            assert_eq!(&decoded, expected);
        }
        assert!(try_read_frame::<_, DaemonRequest>(&mut cursor).unwrap().is_none());

        let resp = DaemonResponse::AttachReplay {
            pane_id,
            epoch: 3,
            from_seq: 10,
            to_seq: 12,
            chunks_b64: vec!["YQ==".to_string(), "Yg==".to_string()],
        };
        let mut resp_wire = Vec::new();
        write_frame(&mut resp_wire, &resp).unwrap();
        let decoded_resp: DaemonResponse = read_frame(&mut Cursor::new(resp_wire)).unwrap();
        assert_eq!(decoded_resp, resp);
    }

    #[test]
    fn frame_rejects_zero_and_oversized_lengths() {
        let zero = 0u32.to_be_bytes();
        assert!(read_frame::<_, DaemonRequest>(&mut Cursor::new(zero)).is_err());

        let huge = ((MAX_FRAME_BYTES as u32) + 1).to_be_bytes();
        assert!(read_frame::<_, DaemonRequest>(&mut Cursor::new(huge)).is_err());
    }

    #[test]
    fn replay_ring_eviction_and_cheap_replay_threshold() {
        let mut ring = ReplayRing::new();
        let s1 = ring.push(b"hello ".to_vec());
        let s2 = ring.push(b"world!".to_vec());
        assert_eq!(s1, 1);
        assert_eq!(s2, 2);

        // Exact catch-up returns empty delta.
        let (latest, empty) = ring.delta_since(2).unwrap();
        assert_eq!(latest, 2);
        assert!(empty.is_empty());

        // Delta from seq 0 returns both chunks.
        let (latest, chunks) = ring.delta_since(0).unwrap();
        assert_eq!(latest, 2);
        assert_eq!(chunks, vec![b"hello ".as_slice(), b"world!".as_slice()]);

        // Future sequence number forces snapshot fallback.
        assert!(ring.delta_since(99).is_none());

        // Push > CHEAP_REPLAY_BYTES (64 KiB) in 4 KiB chunks -> delta_since(0) returns None,
        // while a recent have_seq within 64 KiB still gets a cheap delta!
        let mut last_seq = s2;
        for _ in 0..20 {
            last_seq = ring.push(vec![b'x'; 4096]);
        }
        assert!(ring.total_bytes() > CHEAP_REPLAY_BYTES);
        assert!(ring.delta_since(0).is_none());

        let recent_have = last_seq - 10; // 10 * 4 KiB = 40 KiB <= 64 KiB
        let (to_seq, recent_chunks) = ring.delta_since(recent_have).unwrap();
        assert_eq!(to_seq, last_seq);
        assert_eq!(recent_chunks.len(), 10);

        // Push enough 32 KiB chunks to exceed REPLAY_CAP_BYTES (1 MiB) and trigger eviction.
        for _ in 0..40 {
            last_seq = ring.push(vec![b'z'; 32 * 1024]);
        }
        assert!(ring.total_bytes() <= REPLAY_CAP_BYTES);
        assert!(ring.oldest_seq().unwrap() > 1);
        // Old sequence evicted -> snapshot required.
        assert!(ring.delta_since(1).is_none());
        // Single latest chunk (32 KiB <= 64 KiB) -> cheap delta works!
        let (to_seq, tail) = ring.delta_since(last_seq - 1).unwrap();
        assert_eq!(to_seq, last_seq);
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].len(), 32 * 1024);

        // Single chunk larger than REPLAY_CAP_BYTES evicts everything cleanly.
        let giant_seq = ring.push(vec![b'g'; REPLAY_CAP_BYTES + 1]);
        assert_eq!(giant_seq, last_seq + 1);
        assert!(ring.is_empty());
        assert_eq!(ring.total_bytes(), 0);
        assert!(ring.delta_since(last_seq).is_none());
        let (up_to_date, empty) = ring.delta_since(giant_seq).unwrap();
        assert_eq!(up_to_date, giant_seq);
        assert!(empty.is_empty());
    }

    #[test]
    fn hibernation_snapshot_compresses_and_roundtrips_with_tail_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pane.thib");

        let scrollback: Vec<String> = (0..700)
            .map(|i| format!("scrollback line {i:04}: repeated text for compression ratio check"))
            .collect();
        let snap = HibernationSnapshot {
            pane_id: PaneId::new(),
            cwd: PathBuf::from("/Users/test/workspace"),
            shell: "/bin/zsh".to_string(),
            cols: 120,
            rows: 36,
            title: Some("cargo test".to_string()),
            screen_text: "prompt$ ls\nCargo.toml\ncrates\n".to_string(),
            scrollback_lines: scrollback.clone(),
        };

        write_hibernation_snapshot(&path, &snap).unwrap();

        // Verify THIB0001 magic header, compression effectiveness, and 0600 Unix permissions.
        let disk_bytes = fs::read(&path).unwrap();
        assert!(disk_bytes.starts_with(HIBERNATION_MAGIC));
        let raw_text_bytes: usize = scrollback.iter().map(|s| s.len() + 1).sum();
        assert!(
            disk_bytes.len() < raw_text_bytes / 2,
            "expected compressed snapshot ({}) to be < 50% of raw text ({})",
            disk_bytes.len(),
            raw_text_bytes
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Full roundtrip verification.
        let loaded = read_hibernation_snapshot(&path).unwrap();
        assert_eq!(loaded, snap);

        // Chunked tail pagination walks backward across all 700 lines cleanly.
        let mut collected = Vec::new();
        let mut cursor = 0i64;
        loop {
            let (page, next_before) =
                read_hibernation_history_page(&path, cursor, 4 * 1024).unwrap();
            assert!(!page.is_empty());
            collected.push(page);
            match next_before {
                Some(next) => cursor = next,
                None => break,
            }
        }
        collected.reverse();
        let reconstructed: Vec<String> = collected.into_iter().flatten().collect();
        assert_eq!(reconstructed, scrollback);
    }
}
