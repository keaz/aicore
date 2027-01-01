# Keep the old versions of a table

## Task

A `Game` has a board of numbers and all boards from before. Write two functions:

- `play` returns the game after a move: the cell in this row and column has the
  number of the player. The board from before the move is the last one in `past`.
- `undo` returns the game before the last move. A game without a move stays as it
  is.

With the `main` of the start file, the program prints:

```text
[[0, 1], [0, 0]]
[[0, 0], [0, 0]]
```

## Start

```liyana
import std.io;
import std.traits;
import std.vec;

struct Game { board: Vec[Vec[Int]], past: Vec[Vec[Vec[Int]]] }

fn new_game(size: Int) -> Game {
    let mut row: Vec[Int] = [];
    for _ in 0..size { row = vec.push(row, 0); };
    let mut board: Vec[Vec[Int]] = [];
    for _ in 0..size { board = vec.push(board, row); };
    Game { board: board, past: [] }
}

fn play(game: Game, row: Int, column: Int, player: Int) -> Game {
    // Write this function.
}

fn undo(game: Game) -> Game {
    // Write this function.
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let game = play(new_game(2), 0, 1, 1);
    println_str(f"{game.board.debug()}");
    println_str(f"{undo(game).board.debug()}");
    0
}
```

## Check

```liyana
import std.io;
import std.traits;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let start = new_game(2);
    let one = play(start, 0, 0, 1);
    let two = play(one, 1, 1, 2);
    let other = play(one, 1, 0, 2);
    println_str(f"{start.board.debug()} {one.board.debug()} {two.board.debug()} {other.board.debug()}");
    println_str(f"{vec.vec_len(start.past)} {vec.vec_len(two.past)} {two.past.debug()}");
    let back = undo(two);
    println_str(f"{back.board.debug()} {vec.vec_len(back.past)} {two.board.debug()}");
    let start_again = undo(undo(undo(back)));
    println_str(f"{start_again.board.debug()} {vec.vec_len(start_again.past)}");
    0
}
```

## Output

```text
[[0, 0], [0, 0]] [[1, 0], [0, 0]] [[1, 0], [0, 2]] [[1, 0], [2, 0]]
0 2 [[[0, 0], [0, 0]], [[1, 0], [0, 0]]]
[[1, 0], [0, 0]] 1 [[1, 0], [0, 2]]
[[0, 0], [0, 0]] 0
```

## Answer

```liyana
import std.io;
import std.traits;
import std.vec;

struct Game { board: Vec[Vec[Int]], past: Vec[Vec[Vec[Int]]] }

fn new_game(size: Int) -> Game {
    let mut row: Vec[Int] = [];
    for _ in 0..size { row = vec.push(row, 0); };
    let mut board: Vec[Vec[Int]] = [];
    for _ in 0..size { board = vec.push(board, row); };
    Game { board: board, past: [] }
}

fn play(game: Game, row: Int, column: Int, player: Int) -> Game {
    let mut board = game.board;
    board[row][column] = player;
    Game { board: board, past: vec.push(game.past, game.board) }
}

fn undo(game: Game) -> Game {
    match vec.last(game.past) {
        Some(board) => Game { board: board, past: vec.pop(game.past) },
        None => game,
    }
}
```

## Mistake

```liyana wrong output
import std.io;
import std.traits;
import std.vec;

struct Game { board: Vec[Vec[Int]], past: Vec[Vec[Vec[Int]]] }

fn new_game(size: Int) -> Game {
    let mut row: Vec[Int] = [];
    for _ in 0..size { row = vec.push(row, 0); };
    let mut board: Vec[Vec[Int]] = [];
    for _ in 0..size { board = vec.push(board, row); };
    Game { board: board, past: [] }
}

fn play(game: Game, row: Int, column: Int, player: Int) -> Game {
    let mut next = game;
    next.board[row][column] = player;
    next.past = vec.push(next.past, next.board);
    next
}

fn undo(game: Game) -> Game {
    match vec.last(game.past) {
        Some(board) => Game { board: board, past: vec.pop(game.past) },
        None => game,
    }
}
```
