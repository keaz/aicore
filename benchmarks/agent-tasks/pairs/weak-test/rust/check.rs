use tariff::{bill, prices, usage};

fn main() {
    for units in [0, 99, 100, 101, 100000] {
        println!("{units} {}", prices::month_price(units));
    }
    let months = [usage::month("June", 100), usage::month("July", 101)];
    print!("{}", bill::text(&months));
}
