use parcels::{fees, label, parcel};

#[test]
fn a_light_parcel_is_cheap() {
    assert_eq!(fees::weight_fee(1000), 400);
    assert_eq!(fees::weight_fee(1001), 650);
}

#[test]
fn the_label_starts_with_the_zone() {
    assert!(label::text(&parcel::parcel(500, 2)).starts_with("zone 2, 500 g"));
}
