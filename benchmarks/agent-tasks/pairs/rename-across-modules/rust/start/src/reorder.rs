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
    let count = stock::count(items, name);
    if needed > count { needed - count } else { 0 }
}
