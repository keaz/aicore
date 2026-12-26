fn main() {
    let size = 5000;
    let mut items: Vec<i64> = Vec::new();
    for i in 0..size {
        items.push(i as i64);
    }
    for _ in 0..4000 {
        for i in 0..size {
            items[i] = (items[i] * 31 + i as i64) % 1000003;
        }
    }
    let mut total = 0;
    for i in 0..size {
        total += items[i];
    }
    println!("{total}");
}
