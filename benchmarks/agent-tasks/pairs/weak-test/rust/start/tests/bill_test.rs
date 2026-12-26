use tariff::{bill, prices, usage};

#[test]
fn a_small_month_costs_the_small_price() {
    assert_eq!(prices::month_price(80), 500);
    assert!(prices::month_price(100) > 0);
}

#[test]
fn a_large_month_costs_more() {
    assert_eq!(prices::month_price(240), 900);
}

#[test]
fn the_bill_adds_all_months() {
    let months = [usage::month("May", 1), usage::month("June", 500)];
    assert_eq!(bill::total(&months), 1400);
}
