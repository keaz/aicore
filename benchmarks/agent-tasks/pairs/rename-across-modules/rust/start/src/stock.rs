pub struct Item {
    pub name: String,
    pub amount: i64,
}

pub fn item(name: &str, amount: i64) -> Item {
    Item {
        name: name.to_string(),
        amount,
    }
}

/// How many pieces of `name` lie on all shelves together.
pub fn count(items: &[Item], name: &str) -> i64 {
    let mut sum = 0;
    for item in items {
        if item.name == name {
            sum += item.amount;
        }
    }
    sum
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
