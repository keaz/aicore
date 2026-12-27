/// Doubles a number until it does not fit. Only with checked arithmetic it stops.
fn main() {
    let mut number = std::hint::black_box(1i64);
    for _ in 0..64 {
        number = std::hint::black_box(number + number);
    }
    println!("{number}");
}
