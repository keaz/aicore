fn main() {
    let size = 1200i64;
    let mut total = 0i64;
    for y in 0..size {
        for x in 0..size {
            let real = 3.0 * (x as f64) / (size as f64) - 2.0;
            let imaginary = 2.0 * (y as f64) / (size as f64) - 1.0;
            let (mut a, mut b, mut steps) = (0.0f64, 0.0f64, 0i64);
            while steps < 200 && a * a + b * b < 4.0 {
                let next = a * a - b * b + real;
                b = 2.0 * a * b + imaginary;
                a = next;
                steps += 1;
            }
            total += steps;
        }
    }
    println!("{total}");
}
