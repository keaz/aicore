use crate::stock::{self, Item};

pub struct Order {
    pub name: String,
    pub amount: i64,
}

pub fn order(name: &str, amount: i64) -> Order {
    Order {
        name: name.to_string(),
        amount,
    }
}

/// How many orders ask for `name`.
pub fn count(all: &[Order], name: &str) -> i64 {
    all.iter().filter(|order| order.name == name).count() as i64
}

/// Whether the stock is large enough for this order alone.
pub fn can_fill(items: &[Item], order: &Order) -> bool {
    stock::available(items, &order.name) >= order.amount
}
