//! Line framing for streamed HTTP bodies: Server-Sent Events (`data: …`) and NDJSON.

use bytes::Bytes;
use futures::{Stream, StreamExt};

/// Split a byte stream into complete text lines (UTF-8 safe across chunk boundaries).
pub fn lines(
    body: impl Stream<Item = reqwest::Result<Bytes>> + Send + 'static,
) -> impl Stream<Item = Result<String, String>> + Send + 'static {
    async_stream::stream! {
        let mut buffer: Vec<u8> = Vec::new();
        futures::pin_mut!(body);
        while let Some(chunk) = body.next().await {
            match chunk {
                Ok(bytes) => {
                    buffer.extend_from_slice(&bytes);
                    while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = buffer.drain(..=pos).collect();
                        let text = String::from_utf8_lossy(&line)
                            .trim_end_matches(['\r', '\n'])
                            .to_string();
                        yield Ok(text);
                    }
                }
                Err(e) => { yield Err(e.to_string()); return; }
            }
        }
        if !buffer.is_empty() {
            yield Ok(String::from_utf8_lossy(&buffer).trim().to_string());
        }
    }
}

/// The payload of an SSE `data:` line; None for comments, events and blank lines.
pub fn data(line: &str) -> Option<&str> {
    line.strip_prefix("data:").map(str::trim)
}
