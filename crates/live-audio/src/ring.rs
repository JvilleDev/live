//! Minimal wait-free single-producer/single-consumer ring buffer of f32 samples.

use std::{
    cell::UnsafeCell,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct Inner {
    buf: UnsafeCell<Box<[f32]>>,
    cap: usize,
    head: AtomicUsize, // total samples read
    tail: AtomicUsize, // total samples written
}

// SAFETY: exactly one Producer writes slots in [tail, head+cap) and exactly one Consumer reads
// slots in [head, tail); the atomics (acquire/release) order those accesses.
unsafe impl Sync for Inner {}

pub struct Producer(Arc<Inner>);
pub struct Consumer(Arc<Inner>);

pub fn ring(capacity: usize) -> (Producer, Consumer) {
    let inner = Arc::new(Inner {
        buf: UnsafeCell::new(vec![0.0; capacity].into_boxed_slice()),
        cap: capacity,
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
    });
    (Producer(inner.clone()), Consumer(inner))
}

impl Producer {
    /// Push as many samples as fit; returns the number written (the rest is an overrun).
    pub fn push(&self, data: &[f32]) -> usize {
        let i = &*self.0;
        let tail = i.tail.load(Ordering::Relaxed);
        let head = i.head.load(Ordering::Acquire);
        let n = data.len().min(i.cap - (tail - head));
        // SAFETY: see `unsafe impl Sync`.
        let buf = unsafe { &mut *i.buf.get() };
        for (k, v) in data[..n].iter().enumerate() {
            buf[(tail + k) % i.cap] = *v;
        }
        i.tail.store(tail + n, Ordering::Release);
        n
    }
}

impl Consumer {
    pub fn available(&self) -> usize {
        let i = &*self.0;
        i.tail.load(Ordering::Acquire) - i.head.load(Ordering::Relaxed)
    }

    /// Pop up to `out.len()` samples; returns the number read.
    pub fn pop(&self, out: &mut [f32]) -> usize {
        let i = &*self.0;
        let head = i.head.load(Ordering::Relaxed);
        let n = out.len().min(i.tail.load(Ordering::Acquire) - head);
        // SAFETY: see `unsafe impl Sync`.
        let buf = unsafe { &*i.buf.get() };
        for (k, o) in out[..n].iter_mut().enumerate() {
            *o = buf[(head + k) % i.cap];
        }
        i.head.store(head + n, Ordering::Release);
        n
    }

    /// Discard up to `n` samples (used to bound latency).
    pub fn skip(&self, n: usize) -> usize {
        let i = &*self.0;
        let head = i.head.load(Ordering::Relaxed);
        let n = n.min(i.tail.load(Ordering::Acquire) - head);
        i.head.store(head + n, Ordering::Release);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_pop_wraps_and_reports_overrun() {
        let (p, c) = ring(8);
        assert_eq!(p.push(&[1.0; 6]), 6);
        assert_eq!(p.push(&[2.0; 6]), 2); // only 2 free
        let mut out = [0.0; 5];
        assert_eq!(c.pop(&mut out), 5);
        assert_eq!(p.push(&[3.0; 4]), 4); // wraps
        let mut rest = [0.0; 16];
        let n = c.pop(&mut rest);
        assert_eq!(n, 7);
        assert_eq!(&rest[..7], &[1.0, 2.0, 2.0, 3.0, 3.0, 3.0, 3.0]);
    }

    #[test]
    fn threaded_transfer_is_lossless_in_order() {
        let (p, c) = ring(1024);
        let t = std::thread::spawn(move || {
            let mut i = 0u32;
            while i < 100_000 {
                if p.push(&[i as f32]) == 1 {
                    i += 1;
                }
            }
        });
        let mut next = 0u32;
        let mut b = [0.0f32; 1];
        while next < 100_000 {
            if c.pop(&mut b) == 1 {
                assert_eq!(b[0], next as f32);
                next += 1;
            }
        }
        t.join().unwrap();
    }
}
