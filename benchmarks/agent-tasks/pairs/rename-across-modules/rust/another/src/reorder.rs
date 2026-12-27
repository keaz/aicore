use crate::orders::Order;
use crate::stock::{self, Item};

/// How many pieces of `name` to buy, so that all orders for it can be filled.
pub fn missing(items: &[Item], wanted: &[Order], name: &str) -> i64 {
    let mut needed = 0;
    for order in wanted {
        if order.name == name {
            needed += order.amount;
        }
    }
    let have = stock::available(items, name);
    if needed > have { needed - have } else { 0 }
}
