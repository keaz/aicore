use std::rc::Rc;

#[derive(Clone)]
pub struct Card {
    pub name: String,
    pub points: i64,
    pub is_done: bool,
}

pub struct Board {
    pub cards: Rc<Vec<Card>>,
}

pub fn card(name: &str, points: i64, is_done: bool) -> Card {
    Card {
        name: name.to_string(),
        points,
        is_done,
    }
}

/// The cards in one line.
pub fn text(cards: &[Card]) -> String {
    let parts: Vec<String> = cards
        .iter()
        .map(|card| {
            let done = if card.is_done { " done" } else { "" };
            format!("{} {}{done}", card.name, card.points)
        })
        .collect();
    parts.join(", ")
}

impl Card {
    fn raise(&mut self, step: i64) {
        self.points += step;
    }
}

pub fn raise_open(board: &mut Board, step: i64) {
    let cards = Rc::make_mut(&mut board.cards);
    cards
        .iter_mut()
        .filter(|card| !card.is_done)
        .for_each(|card| card.raise(step));
}
