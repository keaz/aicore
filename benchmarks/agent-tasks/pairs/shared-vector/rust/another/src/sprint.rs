use crate::cards::{self, Board, Card, raise_open};
use std::rc::Rc;

pub struct History {
    pub sprints: Vec<Rc<Vec<Card>>>,
}

pub fn no_history() -> History {
    History {
        sprints: Vec::new(),
    }
}

/// One line for each sprint, the oldest one first.
pub fn text(history: &History) -> String {
    let mut text = String::new();
    for (index, saved) in history.sprints.iter().enumerate() {
        text += &format!("sprint {}: {}\n", index + 1, cards::text(saved));
    }
    text
}

fn save(history: &mut History, cards: Rc<Vec<Card>>) {
    history.sprints.push(cards);
}

pub fn close(board: &mut Board, history: &mut History) {
    let before = board.cards.clone();
    raise_open(board, 1);
    save(history, before);
}
