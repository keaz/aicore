use crate::prices;
use crate::usage::Month;

/// The price of all months together, in cents.
pub fn total(months: &[Month]) -> i64 {
    let mut sum = 0;
    for month in months {
        sum += prices::month_price(month.units);
    }
    sum
}

/// The bill, with one line for each month.
pub fn text(months: &[Month]) -> String {
    let mut text = String::new();
    for month in months {
        let price = prices::month_price(month.units);
        text += &format!("{} {} units, {price} cents\n", month.name, month.units);
    }
    text + &format!("year {} cents\n", total(months))
}
