use board::cards::{self, Board};
use board::sprint;
use std::rc::Rc;

fn main() {
    let list = vec![
        cards::card("login", 3, false),
        cards::card("search", 5, true),
        cards::card("export", 2, false),
    ];
    let mut board = Board {
        cards: Rc::new(list),
    };
    let mut history = sprint::no_history();
    for _ in 0..2 {
        sprint::close(&mut board, &mut history);
    }
    print!("{}", sprint::text(&history));
    println!("now: {}", cards::text(&board.cards));
}
