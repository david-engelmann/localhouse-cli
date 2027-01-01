//! Bounded ring-buffer log multiplexer with automatic secret scrubbing.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::scrub::scrub_secrets;
use crate::time::now_rfc3339;

/// Default number of retained lines in the in-memory ring buffer.
pub const DEFAULT_LOG_CAPACITY: usize = 2_000;

/// Default broadcast channel capacity for live SSE subscribers.
pub const DEFAULT_BROADCAST_CAPACITY: usize = 512;

/// Origin stream for a multiplexed log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogStream {
    Stdout,
    Stderr,
    Orchestrator,
}

/// A single scrubbed log entry stored in [`LogBuffer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Monotonically increasing sequence number.
    pub seq: u64,
    /// UTC RFC-3339 timestamp when the line was ingested.
    pub timestamp: String,
    /// Source service name (`orchestrator`, `auth`, `zerobus`, etc.).
    pub service: String,
    /// Stream origin (`stdout`, `stderr`, or `orchestrator`).
    pub stream: LogStream,
    /// Secret-scrubbed log line.
    pub line: String,
}

struct Inner {
    capacity: usize,
    next_seq: u64,
    entries: VecDeque<LogEntry>,
}

/// Thread-safe bounded ring buffer with a live broadcast fan-out.
#[derive(Clone)]
pub struct LogBuffer {
    inner: Arc<Mutex<Inner>>,
    tx: broadcast::Sender<LogEntry>,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_LOG_CAPACITY)
    }
}

impl LogBuffer {
    /// Creates a new bounded ring buffer retaining at most `capacity` entries.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        let (tx, _rx) = broadcast::channel(DEFAULT_BROADCAST_CAPACITY);
        Self {
            inner: Arc::new(Mutex::new(Inner {
                capacity: cap,
                next_seq: 1,
                entries: VecDeque::with_capacity(cap.min(256)),
            })),
            tx,
        }
    }

    /// Returns the configured maximum number of retained lines.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.inner
            .lock()
            .map_or(DEFAULT_LOG_CAPACITY, |guard| guard.capacity)
    }

    /// Scrubs and appends a log line, evicting the oldest entry if full.
    pub fn push(&self, service: impl Into<String>, stream: LogStream, raw_line: &str) -> LogEntry {
        let entry = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let seq = guard.next_seq;
            guard.next_seq = guard.next_seq.saturating_add(1);
            let entry = LogEntry {
                seq,
                timestamp: now_rfc3339(),
                service: service.into(),
                stream,
                line: scrub_secrets(raw_line),
            };
            if guard.entries.len() >= guard.capacity {
                guard.entries.pop_front();
            }
            guard.entries.push_back(entry.clone());
            entry
        };
        // Ignore SendError when no SSE subscribers are connected.
        let _ = self.tx.send(entry.clone());
        entry
    }

    /// Returns up to `limit` most recent entries, optionally filtered by service name.
    #[must_use]
    pub fn recent(&self, limit: usize, service: Option<&str>) -> Vec<LogEntry> {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let iter = guard
            .entries
            .iter()
            .rev()
            .filter(|entry| service.is_none_or(|svc| entry.service == svc))
            .take(limit);
        let mut out: Vec<LogEntry> = iter.cloned().collect();
        out.reverse();
        out
    }

    /// Subscribes to newly appended scrubbed log entries.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<LogEntry> {
        self.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_evicts_oldest_and_scrubs_secrets() {
        let buf = LogBuffer::new(3);
        let fake_dapi = format!("dapi{}", "0123456789abcdef");
        buf.push("zerobus", LogStream::Stdout, "line 1");
        buf.push("zerobus", LogStream::Stdout, &format!("token={fake_dapi}"));
        buf.push("sqlhouse", LogStream::Stderr, "line 3");
        buf.push("zerobus", LogStream::Stdout, "line 4");

        let all = buf.recent(10, None);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].seq, 2);
        assert!(!all[0].line.contains(&fake_dapi));
        assert!(all[0].line.contains("[REDACTED_DAPI_TOKEN]"));

        let only_zb = buf.recent(10, Some("zerobus"));
        assert_eq!(only_zb.len(), 2);
        assert_eq!(only_zb[1].line, "line 4");
    }
}
