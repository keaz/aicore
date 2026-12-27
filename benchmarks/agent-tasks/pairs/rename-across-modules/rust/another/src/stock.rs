pub struct Item {
    pub name: String,
    pub on_hand: i64,
}

pub fn item(name: &str, on_hand: i64) -> Item {
    Item {
        name: name.to_string(),
        on_hand,
    }
}

/// How many pieces of `name` lie on all shelves together.
pub fn available(items: &[Item], name: &str) -> i64 {
    let shelves = items.iter().filter(|item| item.name == name);
    shelves.map(|item| item.on_hand).sum()
}

/// The names that are on a shelf, each one once and in their order.
pub fn names(items: &[Item]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for item in items {
        if !found.contains(&item.name) {
            found.push(item.name.clone());
        }
    }
    found
}
