fn main() {
    let mut items: Vec<i64> = Vec::with_capacity(4_000_000);
    for i in 0..4_000_000 {
        items.push(i);
    }
    let kept = items.clone();
    items[0] = 123;
    println!("{}", kept[0] + items[0] + items[items.len() - 1]);
}
