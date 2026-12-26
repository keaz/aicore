use parcels::{fees, label, parcel};

fn heavy(grams: i64) -> String {
    let one = parcel::parcel(grams, 1);
    let answer = if parcel::is_heavy(&one) { "yes" } else { "no" };
    format!("{grams}: {answer} {}", fees::heavy_fee(&one))
}

fn price(grams: i64, zone: i64) -> i64 {
    fees::price(&parcel::parcel(grams, zone))
}

fn main() {
    println!("heavy {}, {}", heavy(20000), heavy(20001));
    let zones: Vec<String> = (1..=4)
        .map(|zone| fees::zone_fee(zone).to_string())
        .collect();
    println!("zones {}", zones.join(" "));
    println!(
        "price {} {} {}",
        price(1, 1),
        price(20001, 2),
        price(20001, 3)
    );
    println!("{}", label::text(&parcel::parcel(20000, 4)));
    println!("{}", label::text(&parcel::parcel(20001, 1)));
}
