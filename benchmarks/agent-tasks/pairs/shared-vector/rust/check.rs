use board::cards::{self, Board};
use board::sprint;
use std::rc::Rc;

/// Many changes of one large list, for the measurement of the cost.
fn sum_of_many() -> i64 {
    let list = (0..2000)
        .map(|number| cards::card("x", number, number == 1000))
        .collect();
    let mut board = Board {
        cards: Rc::new(list),
    };
    for _ in 0..200 {
        cards::raise_open(&mut board, 3000);
        cards::raise_open(&mut board, 1);
    }
    board.cards.iter().map(|card| card.points).sum()
}

fn main() {
    let list = Rc::new(vec![
        cards::card("a", 1, false),
        cards::card("b", 20, true),
        cards::card("c", 20, false),
    ]);
    let other = Board {
        cards: Rc::clone(&list),
    };
    let mut board = Board { cards: list };
    cards::raise_open(&mut board, 10);
    println!("raised: {}", cards::text(&board.cards));
    println!("other board: {}", cards::text(&other.cards));
    let mut history = sprint::no_history();
    sprint::close(&mut board, &mut history);
    sprint::close(&mut board, &mut history);
    print!("{}", sprint::text(&history));
    println!("now: {}", cards::text(&board.cards));
    let mut empty = Board {
        cards: Rc::new(Vec::new()),
    };
    cards::raise_open(&mut empty, 1);
    println!("empty: {}", cards::text(&empty.cards));
    println!("sum {}", sum_of_many());
}
