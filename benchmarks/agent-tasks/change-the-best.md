# Find an element and change it

## Task

Write two functions. Both work on the player with the most points, and on the first
one of them when several have the same points. Write the search only once, in a
function of your own that both use. The list has at least one player.

- `reward` gives this player 10 points and the prize `cup`.
- `send_home` sets the points of this player to 0 and returns the name.

With the `main` of the start file, the program prints:

```text
bob 19 1 cup
bob goes home
ada leads
```

## Start

```liyana
import std.io;
import std.vec;

struct Player { name: String, points: Int, prizes: Vec[String] }

fn reward(players: RefMut[Vec[Player]]) -> () {
    // Write this function.
}

fn send_home(players: RefMut[Vec[Player]]) -> String {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let mut players = [
        Player { name: "ada", points: 7, prizes: [] },
        Player { name: "bob", points: 9, prizes: [] },
    ];
    reward(&mut players);
    println_str(f"{players[1].name} {players[1].points} {vec.vec_len(players[1].prizes)} cup");
    println_str(f"{send_home(&mut players)} goes home");
    println_str(f"{send_home(&mut players)} leads");
    0
}
```

## Check

```liyana
import std.io;
import std.string;
import std.vec;

fn show(players: Vec[Player]) -> () effects { io } capabilities { io } {
    for player in players {
        let prizes = string.join(player.prizes, ",");
        println_str(f"{player.name} {player.points} {prizes}");
    };
}

fn main() -> Int effects { io } capabilities { io } {
    let mut players: Vec[Player] = [];
    for name in ["a", "b", "c"] {
        players = vec.push(players, Player { name: name, points: 5, prizes: ["pin"] });
    };
    let before = players;
    reward(&mut players);
    reward(&mut players);
    show(players);
    println_str(send_home(&mut players));
    println_str(send_home(&mut players));
    reward(&mut players);
    show(players);
    show(before);
    0
}
```

## Output

```text
a 25 pin,cup,cup
b 5 pin
c 5 pin
a
b
a 0 pin,cup,cup
b 0 pin
c 15 pin,cup
a 5 pin
b 5 pin
c 5 pin
```

## Answer

```liyana
import std.io;
import std.vec;

struct Player { name: String, points: Int, prizes: Vec[String] }

// The player with the most points.
fn best(players: Vec[Player]) -> Int {
    let mut at = 0;
    for i in 1..vec.vec_len(players) {
        if players[i].points > players[at].points { at = i; };
    };
    at
}

fn reward(players: RefMut[Vec[Player]]) -> () {
    let at = best(*players);
    players[at].points += 10;
    players[at].prizes = vec.push(players[at].prizes, "cup");
}

fn send_home(players: RefMut[Vec[Player]]) -> String {
    let at = best(*players);
    players[at].points = 0;
    players[at].name
}
```

## Mistake

```liyana E1332
import std.io;
import std.vec;

struct Player { name: String, points: Int, prizes: Vec[String] }

// The player with the most points.
fn best(players: RefMut[Vec[Player]]) -> RefMut[Player] {
    let mut at = 0;
    for i in 1..vec.vec_len(*players) {
        if players[i].points > players[at].points { at = i; };
    };
    &mut players[at]
}

fn reward(players: RefMut[Vec[Player]]) -> () {
    let winner = best(players);
    winner.points += 10;
    winner.prizes = vec.push(winner.prizes, "cup");
}

fn send_home(players: RefMut[Vec[Player]]) -> String {
    let winner = best(players);
    winner.points = 0;
    winner.name
}
```

```liyana wrong output
import std.io;
import std.vec;

struct Player { name: String, points: Int, prizes: Vec[String] }

// The player with the most points.
fn best(players: Vec[Player]) -> Player {
    let mut at = 0;
    for i in 1..vec.vec_len(players) {
        if players[i].points > players[at].points { at = i; };
    };
    players[at]
}

fn reward(players: RefMut[Vec[Player]]) -> () {
    let mut winner = best(*players);
    winner.points += 10;
    winner.prizes = vec.push(winner.prizes, "cup");
}

fn send_home(players: RefMut[Vec[Player]]) -> String {
    let mut winner = best(*players);
    winner.points = 0;
    winner.name
}
```
