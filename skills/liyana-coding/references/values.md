# Liyana values and ownership

Use the relevant section when translating code or debugging an unexpected copy,
a missing update or an ownership error. Each block is an independent module
you can save as `sample.liy` and run with `liyana test sample.liy --json` in a
private directory.

## Update the caller's vector

Pass ordinary values by name. Assign the result of `vec.push`. To update a
caller's variable, accept `RefMut[T]` and pass `&mut variable`. Use `vec.get`
when the index can be out of range.

```liyana
import std.testing;
import std.vec;

fn record(out: RefMut[Vec[Int]], count: Int) -> () {
    *out = vec.push(*out, count);
}

#[test]
fn keeps_the_previous_version() -> () {
    let previous = [2];
    let mut current = previous;
    record(&mut current, 3);
    assert(vec.get(previous, 1).is_none());
    assert_eq(vec.get(current, 1).unwrap_or(0), 3);
}
```

`String`, `Bytes` and vectors of data behave as values. A `Map`, `FileHandle`
or type with a `drop` method has one owner. Moving a unique field can prevent
reuse of the enclosing value. For `E1277` find the first call or assignment
that took ownership. Inspect the callee with `liyana context`. Pass a narrower
input or return the owner if the caller still needs it.

## Persist a thread-local update

A runtime thread receives a snapshot from `tl_get`. Change it locally, then
store the result with `tl_set` for this thread. For data shared across
threads, choose an appropriate synchronization primitive instead.

```liyana
import std.concurrent;
import std.io;
import std.testing;
import std.vec;

#[test]
fn writes_back_the_new_list() -> () effects { concurrency } capabilities { concurrency } {
    let Ok(slot) = try_thread_local(|| -> Vec[Int] {
        [1]
    }) else {
        panic("thread-local allocation failed")
    };
    let next = vec.push(tl_get(slot), 2);
    assert_eq(vec.vec_len(tl_get(slot)), 1);
    tl_set(slot, next);
    assert_eq(vec.vec_len(tl_get(slot)), 2);
}
```

The test fails immediately if setup fails. In application code handle
`ConcurrencyError` or propagate it with `?`. Read a task's join result and
account for failure on every return path.

## Read a byte range

Use `bytes.byte_view` for a checked half-open range. Offsets within the
view start at zero. A `ByteView` keeps the original buffer alive, even for
an empty range. To retain only a small slice of a large message, convert
that slice with `bytes.view_to_bytes` and let the view go out of scope.

```liyana
import std.bytes;
import std.testing;

fn tag(packet: Bytes) -> Result[UInt8, BytesError] {
    let header = bytes.byte_view(packet, 1, 3)?;
    bytes.view_at(header, 0)
}

#[test]
fn needs_the_whole_header() -> () {
    assert_eq(tag(bytes.from_string("ABC")).unwrap_or(0u8), 66u8);
    assert(tag(bytes.from_string("AB")).is_err());
}
```

For more detail see the
[ownership guide](https://github.com/keaz/aicore/blob/main/docs/agent-recipes/memory-ownership.md)
and check the signatures against the project’s installed standard library.
