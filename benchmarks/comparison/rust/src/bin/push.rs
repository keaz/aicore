fn main() {
    let mut total = 0;
    for _ in 0..30 {
        let mut items: Vec<i64> = Vec::new();
        for i in 0..300_000 {
            items.push(i);
        }
        total += items.len() as i64 + items[299_999];
    }
    println!("{total}");
}
