fn main() {
    let mut items: Vec<i64> = Vec::new();
    for i in 0..3000 {
        items.push(i);
    }
    let mut total = 0;
    for round in 0..20000 {
        for item in &items {
            total = total + item % 7 + round % 2;
        }
    }
    println!("{total}");
}
