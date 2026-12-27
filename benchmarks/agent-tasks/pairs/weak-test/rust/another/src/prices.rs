use crate::usage::Month;

/// The most units of a month with the small price.
const SMALL_USE: i64 = 100;

/// The price of a month in cents.
pub fn month_price(units: i64) -> i64 {
    match units {
        ..=SMALL_USE => 500,
        _ => 900,
    }
}

/// The price of all months together, in cents.
pub fn price_of_all(months: &[Month]) -> i64 {
    months.iter().map(|month| month_price(month.units)).sum()
}
