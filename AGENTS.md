# Instructions for agents

This repository is the Rust port of revolt/event-loop (https://github.com/revoltphp/event-loop), pinned in `parity/packages.tsv`. It ports the parts of Revolt that symfony/tui uses (php2rust/symfony--symfony-rs, crates/tui): the `EventLoop` facade, the driver's callbacks (defer, delay, repeat, readable and writable streams, signals), its error handling and the `{main}` suspension, and grows only when a user needs more. PHP fibers have no Rust counterpart here: suspensions from inside a callback, `FiberLocal` and the ext-ev, ext-event and ext-uv drivers are not ported. It holds that one Composer package: match upstream's repository and package boundaries, and organise the code inside the crate the Rust way; every module names the upstream files it ports in its `//! Upstream:` line.

Keep upstream MIT license and copyright notices, avoid unsafe code and publish = false until the owner decides to publish. Run `python scripts/port_check.py` before a merge: `cargo +nightly fmt --check`, clippy `-D warnings`, `cargo test --workspace --all-features`, the script tests and the sources, parity and classes checks (it reuses `dev_check.py full`), and run the Unix-only checks in a fresh Linux container when applicable.

## Binary files

Never add or commit binary files. No exceptions.

This rule covers all tracked files, including executables, libraries, build
output, archives, databases, raster images, fonts, media, and test fixtures.
Use text SVG source for icons. Generate binary test data from source during
tests and keep the generated files ignored. Do not use Git LFS or encode a
binary file merely to bypass this rule.

The rule applies to repository contents. Local builds and tests may create
ignored binary output; never stage or commit that output.

