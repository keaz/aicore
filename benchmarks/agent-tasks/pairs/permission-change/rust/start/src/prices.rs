use std::fs;

pub struct Price {
    pub name: String,
    pub cents: i64,
}

/// Reads lines such as `pen 120`. Other lines do not count.
pub fn parse(text: &str) -> Vec<Price> {
    let mut prices = Vec::new();
    for line in text.split('\n') {
        let parts: Vec<&str> = line.split(' ').collect();
        if parts.len() == 2
            && let Ok(cents) = parts[1].parse()
        {
            prices.push(Price {
                name: parts[0].to_string(),
                cents,
            });
        }
    }
    prices
}

/// The prices in a file. A file that cannot be read has no prices.
pub fn load(path: &str) -> Vec<Price> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(_) => Vec::new(),
    }
}

/// The price of one piece, or 0 for a name without a price.
pub fn cents_of(prices: &[Price], name: &str) -> i64 {
    for price in prices {
        if price.name == name {
            return price.cents;
        }
    }
    0
}
