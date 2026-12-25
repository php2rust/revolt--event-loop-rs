//! Upstream: revolt/event-loop test/Driver/TimerQueueTest.php

use php2rs_revolt_event_loop::TimerQueue;

/// `\PHP_INT_MAX` passed as a float.
const PHP_INT_MAX_AS_FLOAT: f64 = 9_223_372_036_854_775_807.0;

#[test]
fn testHeapOrder() {
    let mut values = vec![
        29_022_197.0,
        29_026_651.0,
        29_026_649.0,
        29_032_037.0,
        29_031_955.0,
        29_032_037.0,
        29_031_870.0,
        29_032_136.0,
        29_032_075.0,
        29_032_144.0,
        29_032_160.0,
        29_032_101.0,
        29_032_130.0,
        29_032_091.0,
        29_032_107.0,
        29_032_181.0,
        29_032_137.0,
        29_032_142.0,
        29_032_142.0,
        29_032_146.0,
        29_032_158.0,
        29_032_166.0,
        29_032_177.0,
        29_032_181.0,
        29_032_180.0,
        29_032_184.0,
        29_032_193.0,
        29_032_122.0,
    ];
    let index_to_remove = 16;
    let mut queue = TimerQueue::new();
    let mut id = String::from("a");
    let mut callbacks = Vec::new();
    for &value in &values {
        callbacks.push((id.clone(), value));
        id = increment(&id);
    }
    let to_remove = callbacks[index_to_remove].0.clone();
    for (id, value) in &callbacks {
        queue.insert(id, *value);
    }
    queue.remove(&to_remove);
    values.remove(index_to_remove);
    values.sort_by(f64::total_cmp);
    let mut output = Vec::new();
    while let Some((_, expiration)) = queue.extract(PHP_INT_MAX_AS_FLOAT) {
        output.push(expiration);
    }
    assert_eq!(values, output);
}

/// `str_increment()` for the ids "a" to "ab".
fn increment(id: &str) -> String {
    match id.as_bytes() {
        [b'z'] => "aa".to_owned(),
        [first] => char::from(first + 1).to_string(),
        [b'a', last] => format!("a{}", char::from(last + 1)),
        _ => unreachable!("only up to 28 ids"),
    }
}
