use parcels::{fees, label, parcel};

#[test]
fn a_light_parcel_is_cheap() {
    assert_eq!(fees::weight_fee(1000), 400);
    assert_eq!(fees::weight_fee(1001), 650);
}

#[test]
fn a_long_way_costs_more() {
    assert_eq!(fees::zone_fee(3), 700);
    assert_eq!(fees::zone_fee(4), 950);
}

#[test]
fn the_label_starts_with_the_zone() {
    assert!(label::text(&parcel::parcel(500, 2)).starts_with("zone 2, 500 g"));
}

fn price_of(grams: i64) -> i64 {
    fees::price(&parcel::parcel(grams, 2))
}

#[test]
fn a_heavy_parcel_costs_more() {
    assert_eq!(price_of(20001) - price_of(20000), 900);
}
