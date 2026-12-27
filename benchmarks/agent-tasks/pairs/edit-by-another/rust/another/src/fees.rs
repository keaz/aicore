use crate::parcel::{Parcel, is_heavy};

/// The part of the price for the weight, in cents.
pub fn weight_fee(grams: i64) -> i64 {
    if grams <= 1000 {
        400
    } else if grams <= 5000 {
        650
    } else {
        1200
    }
}

/// The part of the price for the way, in cents.
pub fn zone_fee(zone: i64) -> i64 {
    if zone == 1 {
        return 0;
    }
    if zone == 2 {
        return 250;
    }
    if zone == 3 { 700 } else { 950 }
}

/// The price of a parcel in cents.
pub fn price(parcel: &Parcel) -> i64 {
    let parts = [
        weight_fee(parcel.grams),
        zone_fee(parcel.zone),
        heavy_fee(parcel),
    ];
    parts.iter().sum()
}

pub fn heavy_fee(parcel: &Parcel) -> i64 {
    match is_heavy(parcel) {
        true => 900,
        false => 0,
    }
}
