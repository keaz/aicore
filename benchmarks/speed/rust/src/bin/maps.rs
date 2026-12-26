use std::collections::HashMap;

fn main() {
    let mut numbers: HashMap<i64, i64> = HashMap::new();
    let mut x = 12345i64;
    for _ in 0..500_000 {
        x = (x * 1103515245 + 12345) % 2147483648;
        let key = x % 100_000;
        let count = numbers.get(&key).copied().unwrap_or(0) + 1;
        numbers.insert(key, count);
    }
    let mut words: HashMap<String, i64> = HashMap::new();
    for i in 0..300_000 {
        let key = format!("key{}", i % 20_000);
        let count = words.get(&key).copied().unwrap_or(0) + 1;
        words.insert(key, count);
    }
    println!("{}", numbers.len() + words.len());
}
