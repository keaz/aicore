use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Address {
    street: String,
    city: String,
    zip: i64,
}

#[derive(Serialize, Deserialize)]
struct Customer {
    name: String,
    email: String,
    address: Address,
}

#[derive(Serialize, Deserialize)]
struct Line {
    sku: String,
    count: i64,
    price: f64,
}

#[derive(Serialize, Deserialize)]
struct Order {
    id: i64,
    customer: Customer,
    lines: Vec<Line>,
    paid: bool,
}

fn order(id: i64) -> Order {
    let lines = (0..5)
        .map(|i| Line {
            sku: format!("sku-{}", id * 7 + i),
            count: i + 1,
            price: 2.25,
        })
        .collect();
    Order {
        id,
        customer: Customer {
            name: format!("Customer {id}"),
            email: format!("c{id}@example.com"),
            address: Address {
                street: format!("{id} Long \"Main\" Street"),
                city: "Colombo".to_string(),
                zip: 10000 + id,
            },
        },
        lines,
        paid: id % 2 == 0,
    }
}

fn main() -> Result<(), serde_json::Error> {
    let orders: Vec<Order> = (0..1000).map(order).collect();
    let mut total = 0.0;
    let mut count = 0;
    for _ in 0..20 {
        let text = serde_json::to_string(&orders)?;
        // Without a tree of values between, as a Rust program does it.
        let again: Vec<Order> = serde_json::from_str(&text)?;
        for order in &again {
            for line in &order.lines {
                total += line.price;
                count += line.count;
            }
            if order.paid {
                count += order.customer.address.zip;
            }
        }
    }
    println!("{count} {total:?}");
    Ok(())
}
