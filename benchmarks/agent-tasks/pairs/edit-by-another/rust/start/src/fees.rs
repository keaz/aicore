use crate::parcel::Parcel;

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
    match zone {
        1 => 0,
        2 => 250,
        _ => 500,
    }
}

/// The price of a parcel in cents.
pub fn price(parcel: &Parcel) -> i64 {
    weight_fee(parcel.grams) + zone_fee(parcel.zone)
}
