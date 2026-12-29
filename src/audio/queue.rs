//! Bounded single-producer/single-consumer audio queue.
//!
//! The audio callback (producer) pushes converted mono frames; the
//! session/ASR side (consumer) pops them. The queue is a lock-free ring of
//! `f32` frames with free-running `AtomicU64` head/tail counters:
//!
//! * **No `unsafe`**: each slot is an `AtomicU32` holding the sample's
//!   bits (relaxed loads/stores compile to plain moves). The SPSC
//!   discipline is what keeps the audio in order; breaking it (two
//!   producers, say) can only lose or reorder samples, never cause
//!   undefined behaviour, because no safe call can race a non-atomic cell.
//!
//! * **Bounded**: capacity is fixed at construction (rounded up to a power
//!   of two). Depth can never exceed it — unbounded growth is impossible
//!   by construction.
//! * **Non-blocking**: `try_push`/`pop` only do atomic loads/stores plus
//!   memory copies. No locks, no allocation, no waiting — safe for a
//!   real-time audio callback.
//! * **Overflow policy**: *drop newest* — when the ring is full the
//!   incoming frames that do not fit are dropped and counted. Keeping the
//!   already-queued audio preserves time continuity and caps latency at
//!   `capacity` frames.
//! * **Accounting**: pushed/popped/dropped frame counts, an overrun count
//!   (overflow events), and the observed maximum depth are tracked for
//!   diagnostics.
//! * **Shutdown**: [`AudioQueue::close`] rejects further pushes;
//!   [`AudioQueue::discard_all`] drops remaining frames. A session
//!   shutdown policy chooses between draining (consumer reads what is
//!   left) and discarding.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

/// What to do with queued-but-unread audio when a capture session stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ShutdownPolicy {
    /// Leave queued audio in place so the consumer can drain it.
    #[default]
    Drain,
    /// Drop all queued audio immediately.
    Discard,
}

/// Snapshot of queue counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QueueStats {
    /// Frames accepted into the queue.
    pub pushed_frames: u64,
    /// Frames removed by the consumer.
    pub popped_frames: u64,
    /// Frames dropped because the queue was full (or closed).
    pub dropped_frames: u64,
    /// Number of overflow events (push attempts that hit a full queue).
    pub overruns: u64,
    /// Highest depth ever observed, in frames.
    pub max_depth_frames: u64,
    /// Current depth in frames.
    pub depth_frames: u64,
}

/// Lock-free SPSC ring of mono `f32` frames. See the module docs.
pub struct AudioQueue {
    /// Sample slots, each an `f32` stored as its bits.
    buf: Box<[AtomicU32]>,
    /// Power-of-two capacity in frames.
    cap: usize,
    mask: u64,
    /// Next write position (free-running).
    head: AtomicU64,
    /// Next read position (free-running).
    tail: AtomicU64,
    pushed: AtomicU64,
    popped: AtomicU64,
    dropped: AtomicU64,
    overruns: AtomicU64,
    max_depth: AtomicUsize,
    closed: AtomicBool,
}

impl AudioQueue {
    /// Create a queue holding at least `capacity_frames` frames (rounded
    /// up to a power of two).
    pub fn new(capacity_frames: usize) -> Arc<Self> {
        assert!(capacity_frames > 0, "capacity must be non-zero");
        let cap = capacity_frames.next_power_of_two();
        Arc::new(Self {
            buf: (0..cap)
                .map(|_| AtomicU32::new(0.0f32.to_bits()))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            cap,
            mask: (cap - 1) as u64,
            head: AtomicU64::new(0),
            tail: AtomicU64::new(0),
            pushed: AtomicU64::new(0),
            popped: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            max_depth: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
        })
    }

    /// Capacity in frames (power of two).
    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// Producer side: enqueue `frames`, dropping what does not fit.
    /// Returns the number of frames dropped (0 = all accepted).
    pub fn try_push(&self, frames: &[f32]) -> usize {
        if self.closed.load(Ordering::Acquire) {
            self.dropped
                .fetch_add(frames.len() as u64, Ordering::Relaxed);
            return frames.len();
        }
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let used = head.wrapping_sub(tail) as usize;
        let free = self.cap - used.min(self.cap);
        let accepted = frames.len().min(free);
        let dropped = frames.len() - accepted;

        // The consumer reads these slots only after the Release store on
        // `head` below publishes them (it Acquire-loads `head`), so the
        // relaxed slot stores are ordered before its loads.
        for (i, &s) in frames[..accepted].iter().enumerate() {
            let idx = (head.wrapping_add(i as u64) & self.mask) as usize;
            self.buf[idx].store(s.to_bits(), Ordering::Relaxed);
        }
        self.head
            .store(head.wrapping_add(accepted as u64), Ordering::Release);
        self.pushed.fetch_add(accepted as u64, Ordering::Relaxed);
        if dropped > 0 {
            self.dropped.fetch_add(dropped as u64, Ordering::Relaxed);
            self.overruns.fetch_add(1, Ordering::Relaxed);
        }
        let depth = used + accepted;
        self.max_depth.fetch_max(depth, Ordering::Relaxed);
        dropped
    }

    /// Consumer side: copy up to `out.len()` frames into `out` and return
    /// how many were read (FIFO order).
    pub fn pop(&self, out: &mut [f32]) -> usize {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        let avail = head.wrapping_sub(tail) as usize;
        let n = out.len().min(avail);
        // Slots in `[tail, tail+n)` were published by the producer's
        // Release store on `head` (Acquire-loaded above); the producer
        // reuses them only after the Release store on `tail` below.
        for (i, d) in out[..n].iter_mut().enumerate() {
            let idx = (tail.wrapping_add(i as u64) & self.mask) as usize;
            *d = f32::from_bits(self.buf[idx].load(Ordering::Relaxed));
        }
        self.tail
            .store(tail.wrapping_add(n as u64), Ordering::Release);
        self.popped.fetch_add(n as u64, Ordering::Relaxed);
        n
    }

    /// Consumer side: append everything queued to `out` (may grow `out`;
    /// not for the audio callback).
    pub fn drain_into(&self, out: &mut Vec<f32>) -> usize {
        let mut total = 0;
        loop {
            let start = out.len();
            out.resize(start + 4096, 0.0);
            let n = self.pop(&mut out[start..]);
            out.truncate(start + n);
            total += n;
            if n == 0 {
                break;
            }
        }
        total
    }

    /// Current depth in frames.
    pub fn depth(&self) -> usize {
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Acquire);
        (head.wrapping_sub(tail) as usize).min(self.cap)
    }

    /// Snapshot of all counters.
    pub fn stats(&self) -> QueueStats {
        QueueStats {
            pushed_frames: self.pushed.load(Ordering::Relaxed),
            popped_frames: self.popped.load(Ordering::Relaxed),
            dropped_frames: self.dropped.load(Ordering::Relaxed),
            overruns: self.overruns.load(Ordering::Relaxed),
            max_depth_frames: self.max_depth.load(Ordering::Relaxed) as u64,
            depth_frames: self.depth() as u64,
        }
    }

    /// Close the queue: further pushes are dropped and counted.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    /// Whether the queue is closed.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Drop all queued frames (consumer side, shutdown path). Returns how
    /// many frames were discarded.
    pub fn discard_all(&self) -> u64 {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        let n = head.wrapping_sub(tail);
        self.tail.store(head, Ordering::Release);
        self.dropped.fetch_add(n, Ordering::Relaxed);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_is_send_and_sync_without_unsafe() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<AudioQueue>();
    }

    #[test]
    fn samples_round_trip_bit_exact() {
        let q = AudioQueue::new(8);
        let input = [0.0f32, -0.0, 1.0e-38, -1.0, f32::MAX, f32::MIN_POSITIVE];
        assert_eq!(q.try_push(&input), 0);
        let mut out = [9.0f32; 6];
        assert_eq!(q.pop(&mut out), 6);
        for (a, b) in input.iter().zip(&out) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    #[test]
    fn capacity_rounds_up_to_power_of_two() {
        let q = AudioQueue::new(1000);
        assert_eq!(q.capacity(), 1024);
    }

    #[test]
    fn fifo_order_within_capacity() {
        let q = AudioQueue::new(8);
        assert_eq!(q.try_push(&[1.0, 2.0, 3.0]), 0);
        let mut out = [0.0f32; 3];
        assert_eq!(q.pop(&mut out), 3);
        assert_eq!(out, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn overflow_drops_newest_and_counts() {
        let q = AudioQueue::new(4);
        assert_eq!(q.try_push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 2);
        let s = q.stats();
        assert_eq!(s.pushed_frames, 4);
        assert_eq!(s.dropped_frames, 2);
        assert_eq!(s.overruns, 1);
        assert_eq!(s.depth_frames, 4);
        assert_eq!(s.max_depth_frames, 4);
        // Oldest frames survive; newest were dropped.
        let mut out = [0.0f32; 4];
        assert_eq!(q.pop(&mut out), 4);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn depth_never_exceeds_capacity() {
        let q = AudioQueue::new(4);
        for i in 0..1000 {
            q.try_push(&[i as f32]);
            assert!(q.depth() <= q.capacity());
        }
        let s = q.stats();
        assert_eq!(s.dropped_frames, 1000 - 4);
        assert_eq!(s.overruns, 996);
    }

    #[test]
    fn wraparound_preserves_sequence() {
        let q = AudioQueue::new(8);
        let mut expected = 0u64;
        let mut next_in = 0u64;
        for _ in 0..200 {
            // Interleave bursts of pushes and pops so the ring wraps many
            // times, without overflowing.
            for _ in 0..5 {
                if q.depth() < q.capacity() {
                    assert_eq!(q.try_push(&[next_in as f32]), 0);
                    next_in += 1;
                }
            }
            let mut out = [0.0f32; 3];
            let n = q.pop(&mut out);
            for v in &out[..n] {
                assert_eq!(*v as u64, expected);
                expected += 1;
            }
        }
        // Drain the remainder and verify continuity to the end.
        let mut out = [0.0f32; 16];
        let n = q.pop(&mut out);
        for v in &out[..n] {
            assert_eq!(*v as u64, expected);
            expected += 1;
        }
        assert_eq!(expected, next_in);
    }

    #[test]
    fn close_rejects_pushes() {
        let q = AudioQueue::new(4);
        q.close();
        assert!(q.is_closed());
        assert_eq!(q.try_push(&[1.0]), 1);
        assert_eq!(q.stats().dropped_frames, 1);
    }

    #[test]
    fn discard_all_reports_and_clears() {
        let q = AudioQueue::new(8);
        q.try_push(&[1.0, 2.0, 3.0]);
        assert_eq!(q.discard_all(), 3);
        assert_eq!(q.depth(), 0);
        let s = q.stats();
        assert_eq!(s.dropped_frames, 3);
        assert_eq!(s.popped_frames, 0);
    }

    #[test]
    fn drain_into_appends_everything() {
        let q = AudioQueue::new(16);
        q.try_push(&[1.0, 2.0, 3.0, 4.0]);
        let mut out = Vec::new();
        assert_eq!(q.drain_into(&mut out), 4);
        assert_eq!(out, vec![1.0, 2.0, 3.0, 4.0]);
        assert_eq!(q.depth(), 0);
    }

    #[test]
    fn concurrent_producer_consumer_accounting_is_exact() {
        let q = AudioQueue::new(1024);
        let producer = {
            let q = Arc::clone(&q);
            std::thread::spawn(move || {
                for i in 0..100_000u64 {
                    // Spin briefly when full: the consumer is running.
                    while q.try_push(&[i as f32]) > 0 {
                        std::hint::spin_loop();
                    }
                }
            })
        };
        let mut received = Vec::with_capacity(100_000);
        let mut buf = [0.0f32; 512];
        while received.len() < 100_000 {
            let n = q.pop(&mut buf);
            received.extend_from_slice(&buf[..n]);
        }
        producer.join().unwrap();
        assert_eq!(received.len(), 100_000);
        for (i, v) in received.iter().enumerate() {
            assert_eq!(*v as u64, i as u64, "corruption at {i}");
        }
        let s = q.stats();
        // Every frame was eventually accepted and every frame came out,
        // in order. Spin retries that hit a full queue count as overflow
        // attempts (dropped_frames/overruns may be non-zero).
        assert_eq!(s.pushed_frames, 100_000);
        assert_eq!(s.popped_frames, 100_000);
    }
}
