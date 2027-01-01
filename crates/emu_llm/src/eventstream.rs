//! Pure-Rust decoder for AWS `application/vnd.amazon.eventstream` binary framing
//! used by Amazon Bedrock `ConverseStream`, with full prelude & message CRC32 verification.

use anyhow::{Result, bail};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwsEventFrame {
    pub headers: BTreeMap<String, String>,
    pub payload: Vec<u8>,
}

impl AwsEventFrame {
    pub fn event_type(&self) -> Option<&str> {
        self.headers.get(":event-type").map(String::as_str)
    }

    pub fn message_type(&self) -> Option<&str> {
        self.headers.get(":message-type").map(String::as_str)
    }

    pub fn exception_type(&self) -> Option<&str> {
        self.headers.get(":exception-type").map(String::as_str)
    }
}

#[derive(Debug, Default)]
pub struct AwsEventStreamDecoder {
    buf: Vec<u8>,
}

impl AwsEventStreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds incoming binary bytes and yields all complete, CRC-verified EventStream frames.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<AwsEventFrame>> {
        self.buf.extend_from_slice(chunk);
        let mut frames = Vec::new();

        loop {
            if self.buf.len() < 12 {
                break;
            }
            let total_len =
                u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
            let headers_len =
                u32::from_be_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]) as usize;
            let prelude_crc =
                u32::from_be_bytes([self.buf[8], self.buf[9], self.buf[10], self.buf[11]]);

            if total_len < 16 || total_len > 32 * 1024 * 1024 {
                bail!("invalid AWS EventStream total_len: {total_len}");
            }
            let computed_prelude_crc = crc32fast::hash(&self.buf[..8]);
            if computed_prelude_crc != prelude_crc {
                bail!(
                    "AWS EventStream prelude CRC mismatch: expected {prelude_crc:#010x}, got {computed_prelude_crc:#010x}"
                );
            }
            if self.buf.len() < total_len {
                break;
            }

            let msg_bytes: Vec<u8> = self.buf.drain(..total_len).collect();
            let msg_crc = u32::from_be_bytes([
                msg_bytes[total_len - 4],
                msg_bytes[total_len - 3],
                msg_bytes[total_len - 2],
                msg_bytes[total_len - 1],
            ]);
            let computed_msg_crc = crc32fast::hash(&msg_bytes[..total_len - 4]);
            if computed_msg_crc != msg_crc {
                bail!(
                    "AWS EventStream message CRC mismatch: expected {msg_crc:#010x}, got {computed_msg_crc:#010x}"
                );
            }

            let headers_end = 12 + headers_len;
            if headers_end > total_len - 4 {
                bail!("AWS EventStream headers_len exceeds frame bounds");
            }
            let headers = decode_headers(&msg_bytes[12..headers_end])?;
            let payload = msg_bytes[headers_end..total_len - 4].to_vec();
            frames.push(AwsEventFrame { headers, payload });
        }

        Ok(frames)
    }
}

fn decode_headers(mut bytes: &[u8]) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    while !bytes.is_empty() {
        let name_len = bytes[0] as usize;
        bytes = &bytes[1..];
        if bytes.len() < name_len + 1 {
            bail!("truncated EventStream header name");
        }
        let name = String::from_utf8_lossy(&bytes[..name_len]).into_owned();
        bytes = &bytes[name_len..];
        let value_type = bytes[0];
        bytes = &bytes[1..];

        let value = match value_type {
            0 => "true".to_string(),
            1 => "false".to_string(),
            2 => {
                if bytes.is_empty() {
                    bail!("truncated byte header");
                }
                let v = bytes[0] as i8;
                bytes = &bytes[1..];
                v.to_string()
            }
            3 => {
                if bytes.len() < 2 {
                    bail!("truncated short header");
                }
                let v = i16::from_be_bytes([bytes[0], bytes[1]]);
                bytes = &bytes[2..];
                v.to_string()
            }
            4 => {
                if bytes.len() < 4 {
                    bail!("truncated int header");
                }
                let v = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                bytes = &bytes[4..];
                v.to_string()
            }
            5 | 8 => {
                if bytes.len() < 8 {
                    bail!("truncated long/timestamp header");
                }
                let v = i64::from_be_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
                ]);
                bytes = &bytes[8..];
                v.to_string()
            }
            6 | 7 => {
                if bytes.len() < 2 {
                    bail!("truncated bytes/string header len");
                }
                let len = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
                bytes = &bytes[2..];
                if bytes.len() < len {
                    bail!("truncated bytes/string header body");
                }
                let s = String::from_utf8_lossy(&bytes[..len]).into_owned();
                bytes = &bytes[len..];
                s
            }
            9 => {
                if bytes.len() < 16 {
                    bail!("truncated uuid header");
                }
                let s = hex::encode(&bytes[..16]);
                bytes = &bytes[16..];
                s
            }
            other => bail!("unknown EventStream header type {other}"),
        };
        map.insert(name, value);
    }
    Ok(map)
}

/// Helper used by tests to encode valid AWS binary EventStream frames with CRC32 checksums.
pub fn encode_event_frame(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
    let mut header_bytes = Vec::new();
    for (k, v) in headers {
        header_bytes.push(k.len() as u8);
        header_bytes.extend_from_slice(k.as_bytes());
        header_bytes.push(7u8); // UTF-8 string type
        header_bytes.extend_from_slice(&(v.len() as u16).to_be_bytes());
        header_bytes.extend_from_slice(v.as_bytes());
    }
    let total_len = (12 + header_bytes.len() + payload.len() + 4) as u32;
    let headers_len = header_bytes.len() as u32;

    let mut frame = Vec::with_capacity(total_len as usize);
    frame.extend_from_slice(&total_len.to_be_bytes());
    frame.extend_from_slice(&headers_len.to_be_bytes());
    let prelude_crc = crc32fast::hash(&frame[..8]);
    frame.extend_from_slice(&prelude_crc.to_be_bytes());
    frame.extend_from_slice(&header_bytes);
    frame.extend_from_slice(payload);
    let msg_crc = crc32fast::hash(&frame);
    frame.extend_from_slice(&msg_crc.to_be_bytes());
    frame
}
