use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;

use chrono::Utc;
use uuid::Uuid;

use crate::models::{ConsoleEvent, ConsoleStreamKind, LogLevel};

const DEFAULT_RING_CAPACITY: usize = 2048;

/// Per-VM serial console (`0x3f8`) & system log multiplexer designed for native Rust / Slint UIs.
///
/// - Use [`ConsoleChannel::history`] for `slint::Timer` polling.
/// - Use [`ConsoleChannel::subscribe`] to receive live [`ConsoleEvent`]s on a background thread
///   and push them to the UI via `slint::invoke_from_event_loop`.
pub struct ConsoleChannel {
    vm_id: Uuid,
    seq: AtomicU64,
    ring: Mutex<VecDeque<ConsoleEvent>>,
    subscribers: Mutex<Vec<Sender<ConsoleEvent>>>,
}

impl ConsoleChannel {
    pub fn new(vm_id: Uuid) -> Self {
        Self {
            vm_id,
            seq: AtomicU64::new(0),
            ring: Mutex::new(VecDeque::with_capacity(DEFAULT_RING_CAPACITY)),
            subscribers: Mutex::new(Vec::new()),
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

    /// Subscribes to live [`ConsoleEvent`] updates over a standard library `mpsc::Receiver`.
    /// Dropping the returned receiver automatically unsubscribes on the next emitted event.
    pub fn subscribe(&self) -> Receiver<ConsoleEvent> {
        let (tx, rx) = mpsc::channel();
        self.subscribers
            .lock()
            .expect("ConsoleChannel subscribers poisoned")
            .push(tx);
        rx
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

        let mut subs = self
            .subscribers
            .lock()
            .expect("ConsoleChannel subscribers poisoned");
        subs.retain(|tx| tx.send(event.clone()).is_ok());

        event
    }
}
