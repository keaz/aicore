use std::collections::HashMap;

fn main() {
    let mut groups: HashMap<String, Vec<i64>> = HashMap::new();
    let mut x = 12345i64;
    for _ in 0..1_000_000 {
        x = (x * 1103515245 + 12345) % 2147483648;
        let key = format!("group {}", x / 1024 % 300);
        groups.entry(key).or_default().push(x % 1000);
    }
    let mut total = 0;
    for list in groups.values() {
        let sum: i64 = list.iter().sum();
        total += sum % 1009 * list.len() as i64;
    }
    println!("{total}");
}
