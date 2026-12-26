use crate::fees;
use crate::parcel::Parcel;

/// One line for the label of a parcel.
pub fn text(parcel: &Parcel) -> String {
    let price = fees::price(parcel);
    format!("zone {}, {} g, {price} cents", parcel.zone, parcel.grams)
}
