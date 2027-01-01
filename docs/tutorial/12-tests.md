# 12 Tests

## Goal
Write tests for a function, run them with `liyana test`, and read the message of a test that fails.

## Syntax you need
- `#[test]` in the line before a function makes it a test: `fn some_name() -> () { ... }`.
- `assert_eq(left, right)` fails the test when the two values are not equal. `assert_ne(left, right)` fails it when they are equal.
- `assert(condition)` fails the test when the condition is `false`.
- `#[should_panic]` below `#[test]` marks a test that has to stop with a panic, for example because of a division by zero.

The three functions need `import std.testing;`.

## Runnable snippet
`boxes_for` says how many boxes you need for your eggs. Three tests check it:

```liyana
import std.io;
import std.testing;

fn boxes_for(eggs: Int, box_size: Int) -> Int {
    (eggs + box_size - 1) / box_size
}

#[test]
fn a_full_box_needs_no_second_one() -> () {
    assert_eq(boxes_for(12, 6), 2);
}

#[test]
fn one_more_egg_needs_one_more_box() -> () {
    assert_eq(boxes_for(13, 6), 3);
}

#[test]
#[should_panic]
fn a_box_without_places_stops_the_program() -> () {
    let _ = boxes_for(12, 0);
}

fn main() -> Int effects { io } capabilities { io } {
    println_int(boxes_for(13, 6));
    0
}
```

The name of a test says what has to be true. `let _ =` says that nobody needs the result.

## Run it
Save the program as `eggs.liy`, and run its tests:
```bash
liyana test eggs.liy
```

Expected output:
```text
liyana test: total=3 passed=3 failed=0 level=debug
categories:
- attribute-test: 3
ok [attribute-test] eggs.liy::a_box_without_places_stops_the_program -> panic-observed
ok [attribute-test] eggs.liy::a_full_box_needs_no_second_one -> passed
ok [attribute-test] eggs.liy::one_more_egg_needs_one_more_box -> passed
```

`liyana run eggs.liy` runs `main` and not the tests. It prints `3`.

## A test that fails
In the second test, change the last number from `3` to `2`, and run the tests again. The first line now says `passed=2 failed=1`, and the test has this message:
```text
fail [attribute-test] eggs.liy::one_more_egg_needs_one_more_box -> test exited with status Some(1)
stdout:

stderr:
Liyana panic at eggs.liy:15:5: assertion failed: assert_eq
  left: 3
  right: 2
```

`eggs.liy:15:5` is the place of the assertion: line 15, column 5. `left` is what `boxes_for(13, 6)` returned, and `right` is the number in the test. Some versions print a `stack backtrace` below the message, the list of the functions that were running. You do not need it here.

## What to remember
- `liyana test <file>` runs the tests of a file. The file can have a `main` too.
- A test that fails does not stop the other tests.
- Write the result of your function on the left, and the number that you expect on the right. Then you know which one is wrong in the message.
- [Test workflow](../examples/test-framework-workflow.md) has more, such as tests with random values.
