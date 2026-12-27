fn main() {
    let mut items: Vec<i64> = Vec::new();
    for i in 0..3000 {
        items.push(i);
    }
    for _ in 0..3000 {
        for i in 0..3000 {
            items[i] += 1;
        }
    }
    println!("{}", items[0] + items[2999]);
}
