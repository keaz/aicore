use tariff::{bill, usage};

fn main() {
    let months = [
        usage::month("January", 80),
        usage::month("February", 100),
        usage::month("March", 240),
    ];
    print!("{}", bill::text(&months));
}
