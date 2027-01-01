# Translate three functions from Rust

## Task

The comment in the file has three functions in Rust. Write them in Liyana, with the
same results, but with the parameters and results that the file gives them:
`add_tag` returns the changed user. The user and the list of the caller stay as
they are.
`vec.contains(tags, tag)` says whether a vector has an entry.

With the `main` of the start file, the program prints:

```text
robert 1 2
```

## Start

```liyana
import std.io;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }

// This program is in Rust:
/*
struct User { name: String, tags: Vec<String> }

fn add_tag(user: &mut User, tag: &str) {
    if !user.tags.iter().any(|t| t == tag) {
        user.tags.push(tag.to_string());
    }
}

fn longest_name<'a>(users: &'a [User]) -> &'a str {
    let mut best = "";
    for user in users {
        if user.name.len() > best.len() {
            best = &user.name;
        }
    }
    best
}

fn with_tag(users: &[User], tag: &str) -> Vec<User> {
    let mut result = Vec::new();
    for user in users {
        let mut copy = user.clone();
        add_tag(&mut copy, tag);
        result.push(copy);
    }
    result
}
*/

fn add_tag(user: User, tag: String) -> User {
    // Write this function.
}

fn longest_name(users: Vec[User]) -> String {
    // Write this function.
}

fn with_tag(users: Vec[User], tag: String) -> Vec[User] {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let users = [User { name: "ada", tags: ["x"] }, User { name: "robert", tags: [] }];
    let tagged = with_tag(users, "new");
    let first = tagged[0];
    println_str(f"{longest_name(users)} {vec.vec_len(users[0].tags)} {vec.vec_len(first.tags)}");
    0
}
```

## Check

```liyana
import std.io;
import std.traits;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let users = [User { name: "eve", tags: ["a"] }, User { name: "mallory", tags: ["b", "a"] }, User { name: "bob", tags: [] }];
    let same = users[1];
    let tagged = with_tag(with_tag(users, "a"), "c");
    for user in tagged { println_str(f"{user.name} {user.tags.debug()}"); };
    for user in users { println_str(f"{user.name} {user.tags.debug()}"); };
    println_str(same.tags.debug());
    println_str(longest_name(tagged));
    println_str(add_tag(same, "z").tags.debug());
    let nobody: Vec[User] = [];
    println_str(f"<{longest_name(nobody)}>");
    0
}
```

## Output

```text
eve ["a", "c"]
mallory ["b", "a", "c"]
bob ["a", "c"]
eve ["a"]
mallory ["b", "a"]
bob []
["b", "a"]
mallory
["b", "a", "z"]
<>
```

## Answer

```liyana
import std.io;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }

/*
struct User { name: String, tags: Vec<String> }

fn add_tag(user: &mut User, tag: &str) {
    if !user.tags.iter().any(|t| t == tag) {
        user.tags.push(tag.to_string());
    }
}

fn longest_name<'a>(users: &'a [User]) -> &'a str {
    let mut best = "";
    for user in users {
        if user.name.len() > best.len() {
            best = &user.name;
        }
    }
    best
}

fn with_tag(users: &[User], tag: &str) -> Vec<User> {
    let mut result = Vec::new();
    for user in users {
        let mut copy = user.clone();
        add_tag(&mut copy, tag);
        result.push(copy);
    }
    result
}
*/

fn add_tag(user: User, tag: String) -> User {
    if vec.contains(user.tags, tag) {
        user
    } else {
        User { name: user.name, tags: vec.push(user.tags, tag) }
    }
}

fn longest_name(users: Vec[User]) -> String {
    let mut best = "";
    for user in users {
        if string.len(user.name) > string.len(best) { best = user.name; };
    };
    best
}

fn with_tag(users: Vec[User], tag: String) -> Vec[User] {
    let mut result: Vec[User] = [];
    for user in users { result = vec.push(result, add_tag(user, tag)); };
    result
}
```

## Mistake

```liyana E1214, E1228
import std.io;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }

/*
struct User { name: String, tags: Vec<String> }

fn add_tag(user: &mut User, tag: &str) {
    if !user.tags.iter().any(|t| t == tag) {
        user.tags.push(tag.to_string());
    }
}

fn longest_name<'a>(users: &'a [User]) -> &'a str {
    let mut best = "";
    for user in users {
        if user.name.len() > best.len() {
            best = &user.name;
        }
    }
    best
}

fn with_tag(users: &[User], tag: &str) -> Vec<User> {
    let mut result = Vec::new();
    for user in users {
        let mut copy = user.clone();
        add_tag(&mut copy, tag);
        result.push(copy);
    }
    result
}
*/

fn add_tag(user: User, tag: String) -> User {
    let mut copy = user.clone();
    if !vec.contains(copy.tags, tag) { copy.tags = vec.push(copy.tags, tag); };
    copy
}

fn longest_name(users: Vec[User]) -> String {
    let mut best = "";
    for user in users {
        if string.len(user.name) > string.len(best) { best = user.name; };
    };
    best
}

fn with_tag(users: Vec[User], tag: String) -> Vec[User] {
    let mut result: Vec[User] = [];
    for user in users { result = vec.push(result, add_tag(&user, tag)); };
    result
}
```
