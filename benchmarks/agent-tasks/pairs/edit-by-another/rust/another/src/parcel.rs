/// More than this needs two people.
pub const ONE_PERSON: i64 = 20000;

pub struct Parcel {
    pub grams: i64,
    pub zone: i64,
}

impl Parcel {
    fn weighs_more_than(&self, grams: i64) -> bool {
        self.grams > grams
    }
}

pub fn parcel(grams: i64, zone: i64) -> Parcel {
    Parcel { grams, zone }
}

pub fn is_heavy(parcel: &Parcel) -> bool {
    parcel.weighs_more_than(ONE_PERSON)
}
