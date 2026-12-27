use crate::orders::{self, Order};
use crate::reorder;
use crate::stock::{self, Item};

/// One line for each name. Another program reads the words in front of the numbers.
pub fn lines(items: &[Item], wanted: &[Order]) -> String {
    let mut text = String::new();
    for name in stock::names(items) {
        let pieces = stock::available(items, &name);
        let asked = orders::count(wanted, &name);
        let missing = reorder::missing(items, wanted, &name);
        text += &format!("{name}: count {pieces}, orders {asked}, missing {missing}\n");
    }
    text
}

/// The stock as a table. The first line has the names of its columns.
pub fn table(items: &[Item]) -> String {
    let mut text = String::from("name,amount\n");
    for item in items {
        text += &format!("{},{}\n", item.name, item.on_hand);
    }
    text
}
