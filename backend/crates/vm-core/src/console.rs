use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use chrono::Utc;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::models::{ConsoleEvent, ConsoleStreamKind, LogLevel};

const DEFAULT_RING_CAPACITY: usize = 2048;
const BROADCAST_CAPACITY: usize = 512;

/// Per-VM console & system log multiplexer.
///
/// Retains the most recent [`DEFAULT_RING_CAPACITY`] events in memory for HTTP polling
/// and broadcasts live events over a Tokio channel for WebSocket / Tauri event streaming.
pub struct ConsoleChannel {
    vm_id: Uuid,
    seq: AtomicU64,
    ring: Mutex<VecDeque<ConsoleEvent>>,
    tx: broadcast::Sender<ConsoleEvent>,
}

impl ConsoleChannel {
    pub fn new(vm_id: Uuid) -> Self {
        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        Self {
            vm_id,
            seq: AtomicU64::new(0),
            ring: Mutex::new(VecDeque::with_capacity(DEFAULT_RING_CAPACITY)),
            tx,
        }
    }

    /// Emits a chunk of raw serial (`0x3f8`) output from the guest.
    pub fn emit_serial(&self, data: impl Into<String>) -> ConsoleEvent {
        self.push(ConsoleStreamKind::Serial, None, data.into())
    }

    /// Emits a structured hypervisor system log entry for this VM.
    pub fn emit_log(&self, level: LogLevel, message: impl Into<String>) -> ConsoleEvent {
        self.push(ConsoleStreamKind::SystemLog, Some(level), message.into())
    }

    /// Returns buffered events with `seq > since_seq`.
    pub fn history(&self, since_seq: Option<u64>, limit: Option<usize>) -> Vec<ConsoleEvent> {
        let ring = self.ring.lock().expect("ConsoleChannel ring poisoned");
        let min_seq = since_seq.unwrap_or(0);
        let max_items = limit.unwrap_or(DEFAULT_RING_CAPACITY);

        ring.iter()
            .filter(|ev| ev.seq > min_seq)
            .take(max_items)
            .cloned()
            .collect()
    }

    /// Subscribes to live [`ConsoleEvent`] updates.
    pub fn subscribe(&self) -> broadcast::Receiver<ConsoleEvent> {
        self.tx.subscribe()
    }

    /// Clears buffered console history.
    pub fn clear(&self) {
        let mut ring = self.ring.lock().expect("ConsoleChannel ring poisoned");
        ring.clear();
    }

    fn push(
        &self,
        kind: ConsoleStreamKind,
        level: Option<LogLevel>,
        data: String,
    ) -> ConsoleEvent {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let event = ConsoleEvent {
            seq,
            vm_id: self.vm_id,
            kind,
            level,
            data,
            timestamp: Utc::now(),
        };

        {
            let mut ring = self.ring.lock().expect("ConsoleChannel ring poisoned");
            if ring.len() >= DEFAULT_RING_CAPACITY {
                ring.pop_front();
            }
            ring.push_back(event.clone());
        }

        // Ignore error when there are no active subscribers.
        let _ = self.tx.send(event.clone());
        event
    }
}
