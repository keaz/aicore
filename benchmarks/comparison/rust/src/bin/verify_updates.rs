fn main() {
    let mut items: Vec<i64> = Vec::new();
    for i in 0..3000 {
        items.push(i);
    }
    for _ in 0..30000 {
        for i in 0..items.len() {
            items[i] += 1;
        }
    }
    let mut sum = 0;
    for item in &items {
        sum += item;
    }
    println!("{sum}");
}
