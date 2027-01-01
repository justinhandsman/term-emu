//! Incremental Server-Sent Events (SSE) parser supporting CRLF/LF framing,
//! multi-line `data:` concatenation, and named `event:` dispatch.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
    current_event: Option<String>,
    current_data: Vec<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds raw bytes from an HTTP chunk and returns all complete SSE frames.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        self.buf.extend_from_slice(chunk);
        let mut frames = Vec::new();

        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes = self.buf.drain(..=pos).collect::<Vec<u8>>();
            if line_bytes.ends_with(b"\n") {
                line_bytes.pop();
            }
            if line_bytes.ends_with(b"\r") {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            self.process_line(&line, &mut frames);
        }
        frames
    }

    /// Flushes any trailing buffered frame when the HTTP stream closes.
    pub fn finish(&mut self) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        if !self.buf.is_empty() {
            let rem = std::mem::take(&mut self.buf);
            let line = String::from_utf8_lossy(&rem);
            self.process_line(line.trim_end_matches('\r'), &mut frames);
        }
        if !self.current_data.is_empty() {
            frames.push(SseFrame {
                event: self.current_event.take(),
                data: self.current_data.join("\n"),
            });
            self.current_data.clear();
        }
        frames
    }

    fn process_line(&mut self, line: &str, out: &mut Vec<SseFrame>) {
        if line.is_empty() {
            if !self.current_data.is_empty() {
                out.push(SseFrame {
                    event: self.current_event.take(),
                    data: self.current_data.join("\n"),
                });
                self.current_data.clear();
            } else {
                self.current_event = None;
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, val) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.current_event = Some(val.to_string()),
            "data" => self.current_data.push(val.to_string()),
            _ => {}
        }
    }
}
