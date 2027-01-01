# Remove a key from a tree

## Task

A `Tree` has smaller keys on the left and larger keys on the right. Write two
functions:

- `keys` returns all keys in order, the smallest first.
- `remove_smallest` returns the tree without its smallest key. A tree without
  keys stays as it is.

The tree of the caller stays as it is.

With the `main` of the start file, the program prints:

```text
[3, 5, 8] [5, 8]
```

## Start

```liyana
import std.box;
import std.io;
import std.traits;
import std.vec;

enum Tree { Leaf, Node(Box[Tree], Int, Box[Tree]) }

fn insert(tree: Tree, key: Int) -> Tree {
    match tree {
        Leaf => Node(box.new_box(Leaf()), key, box.new_box(Leaf())),
        Node(left, found, right) => if key < found {
            Node(box.new_box(insert(*left, key)), found, right)
        } else {
            Node(left, found, box.new_box(insert(*right, key)))
        },
    }
}

fn keys(tree: Tree) -> Vec[Int] {
    // Write this function.
}

fn remove_smallest(tree: Tree) -> Tree {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let mut tree = Leaf();
    for key in [5, 3, 8] { tree = insert(tree, key); };
    println_str(f"{keys(tree).debug()} {keys(remove_smallest(tree)).debug()}");
    0
}
```

## Check

```liyana
import std.io;
import std.traits;

fn main() -> Int effects { io } capabilities { io } {
    let mut tree = Leaf();
    for key in [5, 1, 9, 3, 7, 2] { tree = insert(tree, key); };
    let whole = tree;
    for _ in 0..7 {
        tree = remove_smallest(tree);
        println_str(keys(tree).debug());
    };
    println_str(keys(whole).debug());
    0
}
```

## Output

```text
[2, 3, 5, 7, 9]
[3, 5, 7, 9]
[5, 7, 9]
[7, 9]
[9]
[]
[]
[1, 2, 3, 5, 7, 9]
```

## Answer

```liyana
import std.box;
import std.io;
import std.traits;
import std.vec;

enum Tree { Leaf, Node(Box[Tree], Int, Box[Tree]) }

fn insert(tree: Tree, key: Int) -> Tree {
    match tree {
        Leaf => Node(box.new_box(Leaf()), key, box.new_box(Leaf())),
        Node(left, found, right) => if key < found {
            Node(box.new_box(insert(*left, key)), found, right)
        } else {
            Node(left, found, box.new_box(insert(*right, key)))
        },
    }
}

fn keys(tree: Tree) -> Vec[Int] {
    match tree {
        Leaf => [],
        Node(left, key, right) => vec.append(vec.push(keys(*left), key), keys(*right)),
    }
}

fn remove_smallest(tree: Tree) -> Tree {
    match tree {
        Leaf => Leaf(),
        Node(Leaf, _, right) => *right,
        Node(left, key, right) => Node(box.new_box(remove_smallest(*left)), key, right),
    }
}
```

## Mistake

```liyana E1216
import std.box;
import std.io;
import std.traits;
import std.vec;

enum Tree { Leaf, Node(Box[Tree], Int, Box[Tree]) }

fn insert(tree: Tree, key: Int) -> Tree {
    match tree {
        Leaf => Node(box.new_box(Leaf()), key, box.new_box(Leaf())),
        Node(left, found, right) => if key < found {
            Node(box.new_box(insert(*left, key)), found, right)
        } else {
            Node(left, found, box.new_box(insert(*right, key)))
        },
    }
}

fn keys(tree: Tree) -> Vec[Int] {
    match tree {
        Leaf => [],
        Node(left, key, right) => vec.append(vec.push(keys(*left), key), keys(*right)),
    }
}

fn remove_smallest(tree: Tree) -> Tree {
    match tree {
        Leaf => Leaf(),
        Node(Leaf, _, right) => right,
        Node(left, key, right) => Node(remove_smallest(left), key, right),
    }
}
```
