use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Item {
    id: i64,
    name: String,
    price: f64,
    tags: Vec<String>,
}

fn main() -> Result<(), serde_json::Error> {
    let mut items = Vec::new();
    for i in 0..200 {
        let tags = ["a", "bb", "ccc"].map(str::to_string).to_vec();
        items.push(Item {
            id: i,
            name: format!("name {i}"),
            price: 1.5,
            tags,
        });
    }
    let mut total = 0;
    for _ in 0..300 {
        let text = serde_json::to_string(&items)?;
        // `json.parse` gives a value first, so this does too.
        let value: serde_json::Value = serde_json::from_str(&text)?;
        let again: Vec<Item> = serde_json::from_value(value)?;
        total += again.len();
    }
    println!("{total}");
    Ok(())
}
