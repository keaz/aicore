use board::cards::{self, Board};
use board::sprint;
use std::rc::Rc;

fn main() {
    let list = vec![
        cards::card("login", 3, false),
        cards::card("search", 5, true),
        cards::card("export", 2, false),
    ];
    let board = Board {
        cards: Rc::new(list),
    };
    let history = sprint::no_history();
    print!("{}", sprint::text(&history));
    println!("now: {}", cards::text(&board.cards));
}
