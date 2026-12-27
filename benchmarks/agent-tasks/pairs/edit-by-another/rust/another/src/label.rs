use crate::fees;
use crate::parcel::Parcel;

/// What follows after the price.
pub fn heavy(parcel: &Parcel) -> &'static str {
    if fees::heavy_fee(parcel) > 0 {
        ", two people"
    } else {
        ""
    }
}

/// One line for the label of a parcel.
pub fn text(parcel: &Parcel) -> String {
    let mut line = format!("zone {}, {} g", parcel.zone, parcel.grams);
    line += &format!(", {} cents", fees::price(parcel));
    line + heavy(parcel)
}
