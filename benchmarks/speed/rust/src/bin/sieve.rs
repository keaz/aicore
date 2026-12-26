fn main() {
    let size = 5_000_000usize;
    let mut is_prime: Vec<bool> = Vec::new();
    for _ in 0..size {
        is_prime.push(true);
    }
    let mut i = 2;
    while i * i < size {
        if is_prime[i] {
            let mut multiple = i * i;
            while multiple < size {
                is_prime[multiple] = false;
                multiple += i;
            }
        }
        i += 1;
    }
    let mut count = 0;
    for k in 2..size {
        if is_prime[k] {
            count += 1;
        }
    }
    println!("{count}");
}
