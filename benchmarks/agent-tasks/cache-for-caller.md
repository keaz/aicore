# Fill a map of the caller

## Task

Write `ways`. It returns in how many ways one can climb `n` steps, when each move takes
1, 2 or 3 steps: 1 for `n == 0`, 0 for a negative `n`, and else
`ways(n - 1) + ways(n - 2) + ways(n - 3)`.

The function gets a map with the results that are known. It reads a known result from
the map, and it inserts each new result for an `n` above 0. The caller sees the new
entries after the call. Choose the type of the parameter `known` so that the calls in
`main` are right.

With the `main` of the start file, the program prints:

```text
7 4
```

## Start

```liyana
import std.io;
import std.map;

fn ways(n: Int, known: ...) -> Int {
    // Write this function, with the type of `known`.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let mut known: Map[Int, Int] = map.new_map();
    let result = ways(4, &mut known);
    println_str(f"{result} {map.size(known)}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;

fn main() -> Int effects { io } capabilities { io } {
    let mut known: Map[Int, Int] = map.new_map();
    println_int(ways(0, &mut known) + ways(-3, &mut known));
    println_int(map.size(known));
    println_int(ways(50, &mut known));
    println_int(map.size(known));
    map.insert(known, 60, 5);
    println_int(ways(60, &mut known));
    println_int(map.size(known));
    0
}
```

## Output

```text
1
0
10562230626642
50
5
51
```

## Answer

```liyana
import std.io;
import std.map;

fn ways(n: Int, known: RefMut[Map[Int, Int]]) -> Int {
    if n < 0 {
        0
    } else if n == 0 {
        1
    } else {
        match map.get(*known, n) {
            Some(result) => result,
            None => {
                let result = ways(n - 1, known) + ways(n - 2, known) + ways(n - 3, known);
                map.insert(*known, n, result);
                result
            },
        }
    }
}
```

## Mistake

```liyana E1378
import std.io;
import std.map;

fn ways(n: Int, known: Ref[Map[Int, Int]]) -> Int {
    if n < 0 {
        0
    } else if n == 0 {
        1
    } else {
        match map.get(*known, n) {
            Some(result) => result,
            None => {
                let result = ways(n - 1, known) + ways(n - 2, known) + ways(n - 3, known);
                map.insert(*known, n, result);
                result
            },
        }
    }
}
```
