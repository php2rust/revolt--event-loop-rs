# revolt--event-loop-rs

<a href="https://www.php2rust.io/"><img src="php2rust.svg" alt="php2rust — PHP to Rust" width="360" height="88"></a>

[Website](https://www.php2rust.io/) · [All projects](https://github.com/php2rust)

## Purpose

The main purpose of php2rust is to support the migration of applications
built on PHP's Symfony framework to Rust. The long-term goal is to replace
all non-Rust code in those applications while preserving application behavior.

Dependencies are ported as separate projects to keep the code modular,
reduce complexity, and make each component easier to develop and maintain.

**These ports are migration components, not drop-in replacements for PHP
packages.** They provide building blocks for converting applications to Rust;
they are not intended to be installed in an existing PHP application as
package substitutes. Supported behavior is limited to each project's
documented scope.

An unofficial Rust port of [revolt/event-loop](https://github.com/revoltphp/event-loop) v1.1.0, the PHP event loop: the parts that [symfony/tui](https://github.com/symfony/tui) uses. That is the `EventLoop` facade; defer, delay, repeat, readable, writable and signal callbacks; microtasks; the error handler; and the suspension of `{main}`. The driver is upstream's `StreamSelectDriver` on `poll(2)` (rustix), with signals delivered through signal-hook's self-pipe. The upstream revision is pinned in `parity/packages.tsv`; `parity/classes/` lists every upstream file and whether it is ported yet.

PHP runs each callback in a fiber; Rust has no fibers. A callback runs on the stack of `EventLoop::run()` or `Suspension::suspend()`, and the loop keeps its place between runs as upstream's loop fiber does. So a suspension of `{main}` that a callback resumes returns at the same point. A suspension inside a callback cannot suspend, and the ext-ev, ext-event, ext-uv and io_poll drivers and `FiberLocal` are not ported. The loop is per thread: each thread has its own driver.

## Usage

```rust
use php_value::Value;
use revolt_event_loop::EventLoop;

let suspension = EventLoop::get_suspension();
EventLoop::delay(0.1, move |_id| suspension.resume(Value::from("done")))?;
assert_eq!(Value::from("done"), suspension.suspend()?);
```

Callbacks return `Result<(), Thrown>`, which is PHP's "returns or throws". An exception that no error handler takes makes `run()` or `suspend()` return a `Revolt\EventLoop\UncaughtThrowable`, with the exception as its previous one.

## Status

| Package | Tests | Ported | n/a | Pending |
|---|---:|---:|---:|---:|
| revolt/event-loop | 467 | 80 | 319 | 68 |
| **Total** | 467 | 80 | 319 | 68 |

`DriverTest` runs once per driver upstream; its rows are counted under each driver's test class, and only `StreamSelectDriverTest`'s apply here. The pending tests are `TracingDriverTest`'s.

## Checks

There is no hosted CI. Run every gate locally, from any directory:

```sh
python scripts/port_check.py
```

It runs `cargo +nightly fmt --check` (rustfmt.toml has nightly-only options),
clippy with `-D warnings` with and without `--all-features`,
`cargo test --workspace --all-features`, the script tests and the sources,
parity and classes checks. It reuses `dev_check.py full`. Every check runs
even after a failure; the failures are listed at the end. The stream and
signal tests are Unix-only: run them in a Linux container on Windows.

Not affiliated with or endorsed by the Revolt project. See LICENSE and LICENSE-UPSTREAM for copyright and license notices.
