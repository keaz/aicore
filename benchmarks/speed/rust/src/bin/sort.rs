fn main() {
    let mut x = 12345i64;
    let mut items = Vec::new();
    for _ in 0..1_000_000 {
        x = (x * 1103515245 + 12345) % 2147483648;
        items.push(x);
    }
    items.sort();
    println!("{}", items[500_000]);
}
