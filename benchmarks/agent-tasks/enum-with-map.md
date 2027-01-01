# Work with a map inside of an enum

## Task

Write four functions. A guest has no visits and stays a guest.

- `visit` returns the session with one more visit of the page.
- `visits` returns how often the user visited the page.
- `name_of` returns the name of the user, or `guest`.
- `rename` gives the user a new name and keeps the visits. It returns the text
  `OLD is now NEW` with both names, and the session. For a guest the text is
  `guest is now guest`.

With the `main` of the start file, the program prints:

```text
ada is now eva
eva 2
```

## Start

```liyana
import std.io;
import std.map;
import std.vec;

// A user has a name and the number of visits for each page.
enum Session { Guest, User(String, Map[String, Int]) }

fn visit(session: Session, page: String) -> Session {
    // Write this function.
}

fn visits(session: Session, page: String) -> Int {
    // Write this function.
}

fn name_of(session: Session) -> String {
    // Write this function.
}

fn rename(session: Session, name: String) -> (String, Session) {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let session = visit(visit(User("ada", map.new_map()), "home"), "home");
    let (text, renamed) = rename(session, "eva");
    println_str(text);
    let home = visits(renamed, "home");
    println_str(f"{name_of(renamed)} {home}");
    0
}
```

## Check

```liyana
import std.io;
import std.map;

fn show(session: Session) -> () effects { io } capabilities { io } {
    let news = visits(session, "news");
    let home = visits(session, "home");
    println_str(f"{name_of(session)} {news} {home}");
}

fn main() -> Int effects { io } capabilities { io } {
    let pages: Map[String, Int] = map.new_map();
    let mut session = User("bob", pages);
    for page in ["news", "home", "news"] { session = visit(session, page); };
    show(session);
    for name in ["rob", "robert"] {
        let (text, renamed) = rename(session, name);
        println_str(text);
        session = visit(renamed, "home");
    };
    show(session);
    let (text, guest) = rename(visit(Guest(), "news"), "x");
    println_str(text);
    show(guest);
    0
}
```

## Output

```text
bob 2 1
bob is now rob
rob is now robert
robert 2 3
guest is now guest
guest 0 0
```

## Answer

```liyana
import std.io;
import std.map;
import std.vec;

// A user has a name and the number of visits for each page.
enum Session { Guest, User(String, Map[String, Int]) }

fn visit(session: Session, page: String) -> Session {
    match session {
        Guest => Guest(),
        User(name, pages) => {
            let before = match map.get(pages, page) { Some(n) => n, None => 0 };
            User(name, map.insert(pages, page, before + 1))
        },
    }
}

fn visits(session: Session, page: String) -> Int {
    match session {
        Guest => 0,
        User(_, pages) => match map.get(pages, page) { Some(n) => n, None => 0 },
    }
}

fn name_of(session: Session) -> String {
    match session { Guest => "guest", User(name, _) => name }
}

fn rename(session: Session, name: String) -> (String, Session) {
    match session {
        Guest => ("guest is now guest", Guest()),
        User(old, pages) => (f"{old} is now {name}", User(name, pages)),
    }
}
```

## Mistake

```liyana E1277
import std.io;
import std.map;
import std.vec;

// A user has a name and the number of visits for each page.
enum Session { Guest, User(String, Map[String, Int]) }

fn visit(session: Session, page: String) -> Session {
    match session {
        Guest => Guest(),
        User(name, pages) => {
            let before = match map.get(pages, page) { Some(n) => n, None => 0 };
            User(name, map.insert(pages, page, before + 1))
        },
    }
}

fn visits(session: Session, page: String) -> Int {
    match session {
        Guest => 0,
        User(_, pages) => match map.get(pages, page) { Some(n) => n, None => 0 },
    }
}

fn name_of(session: Session) -> String {
    match session { Guest => "guest", User(name, _) => name }
}

fn rename(session: Session, name: String) -> (String, Session) {
    let renamed = match session {
        Guest => Guest(),
        User(_, pages) => User(name, pages),
    };
    (f"{name_of(session)} is now {name_of(renamed)}", renamed)
}
```
