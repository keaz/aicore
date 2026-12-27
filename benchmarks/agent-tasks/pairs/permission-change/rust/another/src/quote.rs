use crate::prices::{Price, cents_of};

pub struct Line {
    pub name: String,
    pub pieces: i64,
}

impl Line {
    /// The price in cents. From 10 pieces on, a line costs a tenth less.
    fn total(&self, price_list: &[Price]) -> i64 {
        let full = cents_of(price_list, &self.name) * self.pieces;
        let less = if self.pieces < 10 { 0 } else { full / 10 };
        full - less
    }
}

/// The price of all lines in cents.
pub fn total(price_list: &[Price], lines: &[Line]) -> i64 {
    lines.iter().map(|line| line.total(price_list)).sum()
}

/// The quote for the customer.
pub fn text(price_list: &[Price], lines: &[Line]) -> String {
    let mut page: Vec<String> = Vec::new();
    for Line { name, pieces } in lines {
        page.push(format!("{pieces} {name} at {}", cents_of(price_list, name)));
    }
    page.push(format!("total {}", total(price_list, lines)));
    page.join("\n") + "\n"
}
