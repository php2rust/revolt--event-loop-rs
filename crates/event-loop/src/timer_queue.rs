//! The binary min-heap of timer callbacks, ordered by expiration.
//!
//! Upstream: revolt/event-loop src/EventLoop/Internal/TimerQueue.php

use std::collections::HashMap;

/// `Revolt\EventLoop\Internal\TimerQueue`: timers by expiration time.
///
/// Upstream keeps the `TimerCallback` objects; a timer's expiration does not change
/// while it is queued, so this heap keeps each timer's id and expiration.
#[derive(Debug, Default)]
pub struct TimerQueue {
    callbacks: Vec<(String, f64)>,
    pointers: HashMap<String, usize>,
}

impl TimerQueue {
    /// An empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts the timer `id`, expiring at `expiration` seconds.
    pub fn insert(&mut self, id: &str, expiration: f64) {
        debug_assert!(!self.pointers.contains_key(id));
        let node = self.callbacks.len();
        self.callbacks.push((id.to_owned(), expiration));
        self.pointers.insert(id.to_owned(), node);
        self.heapify_up(node);
    }

    /// Removes the timer `id`, if it is queued.
    pub fn remove(&mut self, id: &str) {
        if let Some(&node) = self.pointers.get(id) {
            self.remove_and_rebuild(node);
        }
    }

    /// Removes and returns the first timer when it has expired at `now`,
    /// as `(id, expiration)`.
    pub fn extract(&mut self, now: f64) -> Option<(String, f64)> {
        let &(_, expiration) = self.callbacks.first()?;
        if expiration > now {
            return None;
        }
        let first = self.callbacks[0].clone();
        self.remove_and_rebuild(0);
        Some(first)
    }

    /// The expiration of the first timer.
    pub fn peek(&self) -> Option<f64> {
        self.callbacks.first().map(|&(_, expiration)| expiration)
    }

    fn expiration(&self, node: usize) -> f64 {
        self.callbacks[node].1
    }

    fn heapify_up(&mut self, mut node: usize) {
        let expiration = self.expiration(node);
        while node != 0 {
            let parent = (node - 1) >> 1;
            if expiration >= self.expiration(parent) {
                break;
            }
            self.swap(node, parent);
            node = parent;
        }
    }

    fn heapify_down(&mut self, mut node: usize) {
        let length = self.callbacks.len();
        loop {
            let child = (node << 1) + 1;
            if child >= length {
                break;
            }
            let swap = if self.expiration(child) < self.expiration(node)
                && (child + 1 >= length || self.expiration(child) < self.expiration(child + 1))
            {
                // Left child is less than parent and right child.
                child
            } else if child + 1 < length && self.expiration(child + 1) < self.expiration(node) {
                // Right child is less than parent and left child.
                child + 1
            } else {
                // Left and right child are greater than parent.
                break;
            };
            self.swap(node, swap);
            node = swap;
        }
    }

    fn swap(&mut self, left: usize, right: usize) {
        self.callbacks.swap(left, right);
        self.pointers.insert(self.callbacks[left].0.clone(), left);
        self.pointers.insert(self.callbacks[right].0.clone(), right);
    }

    fn remove_and_rebuild(&mut self, node: usize) {
        let last = self.callbacks.len() - 1;
        let removed = self.callbacks.swap_remove(node);
        self.pointers.remove(&removed.0);
        // Nothing to rebuild when the last element was removed.
        if node < last {
            self.pointers.insert(self.callbacks[node].0.clone(), node);
            if node > 0 && self.expiration(node) < self.expiration((node - 1) >> 1) {
                self.heapify_up(node);
            } else {
                self.heapify_down(node);
            }
        }
    }
}
