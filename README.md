<a href="https://php2rust.io"><img src="https://raw.githubusercontent.com/php2rust/.github/main/php2rust.svg" alt="php2rust — PHP to Rust" width="360" height="88"></a>

[Website](https://php2rust.io) · [All projects](https://github.com/php2rust)

_php2rust is an independent project. It is not affiliated with, or endorsed by, the authors of the original PHP software._

# revolt--event-loop-rs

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

An unofficial Rust port of [revolt/event-loop](https://github.com/revoltphp/event-loop) v1.1.0, the PHP event loop: the `EventLoop` facade; defer, delay, repeat, readable, writable and signal callbacks; microtasks; the error handler; the suspension of `{main}` and of callbacks; `FiberLocal`; and the tracing driver. The driver is upstream's `StreamSelectDriver` on `poll(2)` (rustix), with signals delivered through signal-hook's self-pipe. The upstream revision is pinned in `parity/packages.tsv`; `parity/classes/` lists every upstream file and whether it is ported yet.

As in PHP, callbacks run in a fiber: a stack of their own, from the crate [`generator`](https://crates.io/crates/generator). So a callback can suspend in the middle of a function and continue later, while the loop runs other callbacks. The loop keeps its place between runs as upstream's loop fiber does, so a suspension of `{main}` that a callback resumes returns at the same point. The ext-ev, ext-event, ext-uv and io_poll drivers wrap PHP extensions and are not ported.

## Crate

The crate is `php2rs-revolt-event-loop` ([README](crates/event-loop/README.md)).
The old name `revolt-event-loop` still works: `old-name/` forwards to it.
[port.md](crates/event-loop/docs/port.md) shows what is ported, with an
example, and [differences.md](crates/event-loop/docs/differences.md) lists
every known difference from PHP. Nothing is published on crates.io.

## Status

| Package | Tests | Ported | n/a | Pending |
|---|---:|---:|---:|---:|
| revolt/event-loop | 467 | 163 | 304 | 0 |
| **Total** | 467 | 163 | 304 | 0 |

`DriverTest` runs once per driver upstream; its rows are counted under each driver's test class. `StreamSelectDriverTest`'s and `TracingDriverTest`'s apply here.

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
