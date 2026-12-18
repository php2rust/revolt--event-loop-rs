//! The kind of an event loop callback.
//!
//! Upstream: revolt/event-loop src/EventLoop/CallbackType.php

/// `Revolt\EventLoop\CallbackType`: what a callback waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallbackType {
    /// `EventLoop::defer()`.
    Defer,
    /// `EventLoop::delay()`.
    Delay,
    /// `EventLoop::repeat()`.
    Repeat,
    /// `EventLoop::onReadable()`.
    Readable,
    /// `EventLoop::onWritable()`.
    Writable,
    /// `EventLoop::onSignal()`.
    Signal,
}
