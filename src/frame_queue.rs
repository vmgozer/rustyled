//! Bounded FIFO frame queue with `drop-oldest` overrun policy.
//!
//! Hardware- and async-agnostic so it can be reused directly on constrained MCUs.

use crate::framebuffer::Rgb;
use std::collections::VecDeque;

/// Bounded ring buffer holding decoded RGB frames ready for the render loop.
#[derive(Debug)]
pub struct FrameQueue {
    capacity: usize,
    frames: VecDeque<Vec<Rgb>>,
    pub dropped_overrun: u64,
    pub underruns: u64,
    pub pushed_frames: u64,
    pub popped_frames: u64,
}

impl FrameQueue {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            frames: VecDeque::with_capacity(cap),
            dropped_overrun: 0,
            underruns: 0,
            pushed_frames: 0,
            popped_frames: 0,
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Pushes a frame; if full, drops the oldest frame and returns `true` (overrun occurred).
    pub fn push(&mut self, frame: Vec<Rgb>) -> bool {
        let mut dropped = false;
        while self.frames.len() >= self.capacity {
            self.frames.pop_front();
            self.dropped_overrun = self.dropped_overrun.saturating_add(1);
            dropped = true;
        }
        self.frames.push_back(frame);
        self.pushed_frames = self.pushed_frames.saturating_add(1);
        dropped
    }

    /// Pops the oldest queued frame, or returns `None` and increments `underruns`.
    pub fn pop(&mut self) -> Option<Vec<Rgb>> {
        match self.frames.pop_front() {
            Some(f) => {
                self.popped_frames = self.popped_frames.saturating_add(1);
                Some(f)
            }
            None => {
                self.underruns = self.underruns.saturating_add(1);
                None
            }
        }
    }

    /// Clears all buffered frames without altering cumulative counters.
    pub fn clear(&mut self) {
        self.frames.clear();
    }

    /// Resizes capacity and clears buffered frames (used on re-entrant `PUT /api/v1/config`).
    pub fn resize_and_clear(&mut self, new_capacity: usize) {
        self.capacity = new_capacity.max(1);
        self.frames.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_order_and_underrun_tracking() {
        let mut q = FrameQueue::new(3);
        assert_eq!(q.pop(), None);
        assert_eq!(q.underruns, 1);

        assert!(!q.push(vec![Rgb::RED]));
        assert!(!q.push(vec![Rgb::GREEN]));
        assert_eq!(q.len(), 2);
        assert_eq!(q.pop(), Some(vec![Rgb::RED]));
        assert_eq!(q.pop(), Some(vec![Rgb::GREEN]));
        assert_eq!(q.pop(), None);
        assert_eq!(q.underruns, 2);
        assert_eq!(q.pushed_frames, 2);
        assert_eq!(q.popped_frames, 2);
    }

    #[test]
    fn drop_oldest_overrun_keeps_freshest_frames() {
        let mut q = FrameQueue::new(2);
        assert!(!q.push(vec![Rgb::new(1, 0, 0)]));
        assert!(!q.push(vec![Rgb::new(2, 0, 0)]));
        assert!(q.push(vec![Rgb::new(3, 0, 0)]));
        assert_eq!(q.dropped_overrun, 1);
        assert_eq!(q.len(), 2);
        assert_eq!(q.pop(), Some(vec![Rgb::new(2, 0, 0)]));
        assert_eq!(q.pop(), Some(vec![Rgb::new(3, 0, 0)]));
    }

    #[test]
    fn resize_and_clear_updates_capacity() {
        let mut q = FrameQueue::new(4);
        q.push(vec![Rgb::RED]);
        q.push(vec![Rgb::GREEN]);
        q.resize_and_clear(1);
        assert_eq!(q.capacity(), 1);
        assert!(q.is_empty());
        assert!(!q.push(vec![Rgb::BLUE]));
        assert!(q.push(vec![Rgb::WHITE]));
        assert_eq!(q.pop(), Some(vec![Rgb::WHITE]));
    }
}