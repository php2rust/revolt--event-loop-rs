<a href="https://php2rust.io"><img src="https://raw.githubusercontent.com/php2rust/.github/main/php2rust.svg" alt="php2rust — PHP to Rust" width="360" height="88"></a>

[Website](https://php2rust.io) · [All projects](https://github.com/php2rust)

_php2rust is an independent project. It is not affiliated with, or endorsed by, the authors of the original PHP software._

# php2rs-revolt-event-loop

An unofficial Rust port of
[revolt/event-loop](https://github.com/revoltphp/event-loop) 1.1.0: an event
loop with timers, streams, signals and callbacks that can suspend.

[Documentation](https://docs.rs/php2rs-revolt-event-loop) ·
[Source](https://github.com/php2rust/revolt--event-loop-rs/tree/main/crates/event-loop) ·
[Original PHP package](https://github.com/revoltphp/event-loop)

```toml
[dependencies]
php2rs-revolt-event-loop = "0.1.0"
php2rs-compatibility-tools = "0.1.0"
```

```rust
use php2rs_compatibility_tools::value::Value;
use php2rs_revolt_event_loop::EventLoop;

let suspension = EventLoop::get_suspension();
EventLoop::delay(0.1, move |_id| suspension.resume(Value::from("done")))?;
// The loop runs until the callback of the timer resumes this function.
assert_eq!(suspension.suspend()?, Value::from("done"));
```

- [What is ported, with an example](docs/port.md)
- [The differences from PHP](docs/differences.md)

It is a component to move a PHP application to Rust, not a replacement for
the PHP package. Not affiliated with or endorsed by the Revolt project.
See LICENSE and LICENSE-UPSTREAM for copyright and license notices.
