fn small(text: &str, i: i64) -> i64 {
    (text.len() as i64 + i) % 7
}

fn main() {
    let text = format!("text {}", 1);
    let mut total = 0;
    let mut i = 0;
    while i < 50_000_000 {
        total += small(&text, i);
        i += 1;
    }
    println!("{total}");
}
