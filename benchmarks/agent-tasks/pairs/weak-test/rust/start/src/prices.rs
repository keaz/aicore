/// The most units of a month with the small price.
const SMALL_USE: i64 = 100;

/// The price of a month in cents.
pub fn month_price(units: i64) -> i64 {
    if units < SMALL_USE { 500 } else { 900 }
}
