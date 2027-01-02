//! Storage that is separate for `{main}` and for each fiber.
//!
//! Upstream: revolt/event-loop src/EventLoop/FiberLocal.php

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use php2rs_compatibility_tools::value::Thrown;

use crate::driver;
use crate::fiber::FiberId;

type Storage = HashMap<u64, Box<dyn Any>>;

thread_local! {
    /// The values of each fiber, by instance. `None` is `{main}`.
    static LOCAL_STORAGE: RefCell<HashMap<Option<FiberId>, Storage>> = RefCell::default();
}

/// `Fiber::getCurrent()`.
fn current() -> Option<FiberId> {
    driver::with(|driver| driver.current_fiber)
}

/// Forgets the values of a fiber that terminated.
pub fn forget(fiber: FiberId) {
    let values = LOCAL_STORAGE.with_borrow_mut(|storage| storage.remove(&Some(fiber)));
    drop(values);
}

/// `Revolt\EventLoop\FiberLocal`: a value that `{main}` and each callback
/// have separately, for example contextual logging data.
///
/// The loop clears the values of a callback after the callback returns.
pub struct FiberLocal<T> {
    id: u64,
    initializer: Box<dyn Fn() -> Result<T, Thrown>>,
}

impl<T> fmt::Debug for FiberLocal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiberLocal").finish_non_exhaustive()
    }
}

impl<T: Clone + 'static> FiberLocal<T> {
    /// A value that `initializer` makes when it is first read.
    pub fn new(initializer: impl Fn() -> Result<T, Thrown> + 'static) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            initializer: Box::new(initializer),
        }
    }

    /// `set()`: the value of the current callback, or of `{main}`.
    pub fn set(&self, value: T) {
        let fiber = current();
        let previous = LOCAL_STORAGE.with_borrow_mut(|storage| {
            storage
                .entry(fiber)
                .or_default()
                .insert(self.id, Box::new(value))
        });
        // Dropped outside the borrow: it may have a destructor that reads a value.
        drop(previous);
    }

    /// `unset()`: the next read calls the initializer again.
    pub fn unset(&self) {
        let fiber = current();
        let previous =
            LOCAL_STORAGE.with_borrow_mut(|storage| storage.get_mut(&fiber)?.remove(&self.id));
        drop(previous);
    }

    /// `get()`: the value, from the initializer when there is none. Returns
    /// the exception the initializer throws.
    pub fn get(&self) -> Result<T, Thrown> {
        let fiber = current();
        let value = LOCAL_STORAGE.with_borrow(|storage| {
            storage
                .get(&fiber)
                .and_then(|values| values.get(&self.id))
                .and_then(|value| value.downcast_ref::<T>())
                .cloned()
        });
        if let Some(value) = value {
            return Ok(value);
        }
        let value = (self.initializer)()?;
        self.set(value.clone());
        Ok(value)
    }
}

impl FiberLocal<()> {
    /// `FiberLocal::clear()`: forgets every value of `{main}`, or of the
    /// callback that calls it.
    pub fn clear() {
        let fiber = current();
        let cleared = LOCAL_STORAGE.with_borrow_mut(|storage| storage.remove(&fiber));
        drop(cleared);
    }
}

impl<T> Drop for FiberLocal<T> {
    /// Upstream keeps the values in a `WeakMap` by instance.
    fn drop(&mut self) {
        let values = LOCAL_STORAGE.try_with(|storage| {
            storage.try_borrow_mut().map(|mut storage| {
                let removed = storage
                    .values_mut()
                    .filter_map(|values| values.remove(&self.id));
                removed.collect::<Vec<_>>()
            })
        });
        drop(values);
    }
}
