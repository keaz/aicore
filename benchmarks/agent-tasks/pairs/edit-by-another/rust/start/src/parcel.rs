pub struct Parcel {
    pub grams: i64,
    pub zone: i64,
}

pub fn parcel(grams: i64, zone: i64) -> Parcel {
    Parcel { grams, zone }
}
