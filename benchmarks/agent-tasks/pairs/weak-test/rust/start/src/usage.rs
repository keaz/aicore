pub struct Month {
    pub name: String,
    pub units: i64,
}

pub fn month(name: &str, units: i64) -> Month {
    Month {
        name: name.to_string(),
        units,
    }
}
