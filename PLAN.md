# Plan

This repository ports what symfony/tui (php2rust/symfony--symfony-rs,
`crates/tui`) needs from revolt/event-loop, and grows only when a user needs
more. Each dependency has a stack row: what was searched, what was chosen and
why.

## Stack

| Need | Searched | Chosen | Why |
|---|---|---|---|
| The event loop itself (searched December 18) | [danog/revolt-rs](https://packagist.org/packages/danog/revolt-rs), a PHP extension written in Rust that replaces the PHP library (it needs the PHP runtime and fibers); [calloop](https://docs.rs/calloop) (callback loop with timers, fds and Linux-only signals, but its own sources and registration tokens instead of Revolt's string ids, defer/microtask order and enable/disable/reference semantics); [php-tokio](https://docs.rs/php-tokio) (bridges Revolt into tokio for PHP extensions) | Our own port of `AbstractDriver` and `StreamSelectDriver` in `crates/event-loop/src/driver.rs`, with upstream's tick order, callback ids and timer heap | tui's behaviour depends on Revolt's exact order: deferred callbacks in the next tick, timers by expiration, a repeat timer re-enabled before it runs, microtasks after each callback, the loop ending when no enabled and referenced callback is left. Upstream's `DriverTest` checks that order |
| Waiting on streams (searched December 18) | [polling](https://docs.rs/polling) 3 (epoll/kqueue/IOCP; the owner's suggestion), [mio](https://docs.rs/mio) 1, `rustix::event::poll` | [rustix](https://docs.rs/rustix) 1.1.6 `event::poll` (already in symfony-rs's lock) | `polling`'s `Poller::add()` is an `unsafe fn` (the fd must be deleted before it is closed), and this repository forbids unsafe code. `poll(2)` takes the descriptors on each call, as `stream_select()` does, so the loop rebuilds the set every tick like upstream, and regular files report readable at EOF like `stream_select()` (epoll refuses them) |
| Signals (`onSignal()`, pcntl in upstream; searched December 18) | [signal-hook](https://docs.rs/signal-hook) 0.4 (self-pipe, `iterator`, `flag`), calloop's signalfd source (Linux only), `nix::sys::signal` (unsafe `sigaction`) | `signal-hook` 0.4.6 `low_level::pipe::register()`, one Unix socket pair per watched signal (already in symfony-rs's lock) | Safe to register; the pipe wakes `poll(2)` the way a signal interrupts `stream_select()` (EINTR). One difference: when the last callback of a signal goes, signal-hook keeps its handler, so the signal is then ignored instead of getting `SIG_DFL` back as `pcntl_signal($signal, SIG_DFL)` does |
| Ordered maps of callbacks (PHP arrays keep insertion order) | `php_value::PhpArray` (holds PHP values, not callbacks), `Vec` with linear search, [indexmap](https://docs.rs/indexmap) | `indexmap` 2 (already used by symfony-rs) | `getIdentifiers()`, the enable queues and the per-stream callback lists are PHP arrays keyed by id, iterated in insertion order with `unset()`: `IndexMap::shift_remove` keeps that order |
| Exceptions | `php_value::Thrown` (php2rust/compatibility-tools) | `php-value` at the revision symfony-rs pins | Callbacks of symfony-rs return the same `Thrown`, so the loop passes them through unchanged |
