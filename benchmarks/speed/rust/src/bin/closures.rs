#[derive(Clone)]
struct Sale {
    shop: i64,
    #[allow(dead_code)]
    item: String,
    amount: i64,
}

fn main() {
    let mut sales = Vec::new();
    let mut x = 12345i64;
    for i in 0..2000 {
        x = (x * 1103515245 + 12345) % 2147483648;
        sales.push(Sale {
            shop: x / 1024 % 20,
            item: format!("item {}", i % 50),
            amount: x / 4096 % 900,
        });
    }
    let mut total = 0;
    for round in 0..5000i64 {
        let shop = round % 20;
        total += sales
            .iter()
            .filter(|sale| sale.shop == shop)
            .map(|sale| sale.amount * 2)
            .sum::<i64>();
        total += sales
            .iter()
            .filter(|sale| sale.amount > round % 900)
            .count() as i64;
        total += sales
            .iter()
            .find(|sale| sale.amount == round % 900 && sale.shop > 3)
            .map_or(0, |sale| sale.shop);
    }
    println!("{total}");
}
