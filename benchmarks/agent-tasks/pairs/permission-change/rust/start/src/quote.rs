use crate::prices;

pub struct Line {
    pub name: String,
    pub pieces: i64,
}

/// The price of all lines in cents. From 10 pieces on, a line costs a tenth less.
pub fn total(path: &str, lines: &[Line]) -> i64 {
    let mut sum = 0;
    for line in lines {
        let full = prices::cents_of(&prices::load(path), &line.name) * line.pieces;
        sum += if line.pieces >= 10 {
            full - full / 10
        } else {
            full
        };
    }
    sum
}

/// The quote for the customer.
pub fn text(path: &str, lines: &[Line]) -> String {
    let mut text = String::new();
    for line in lines {
        let cents = prices::cents_of(&prices::load(path), &line.name);
        text += &format!("{} {} at {cents}\n", line.pieces, line.name);
    }
    text + &format!("total {}\n", total(path, lines))
}
