use stockroom::orders::Order;
use stockroom::stock::Item;
use stockroom::{orders, reorder, report, stock};

fn yes(is_so: bool) -> &'static str {
    if is_so { "yes" } else { "no" }
}

fn main() {
    let items = [
        Item {
            name: "pen".to_string(),
            on_hand: 5,
        },
        stock::item("ink", 2),
        stock::item("pen", 1),
    ];
    let wanted = [
        Order {
            name: "pen".to_string(),
            amount: 4,
        },
        orders::order("pen", 4),
        orders::order("ink", 1),
    ];
    let available = |name| stock::available(&items, name);
    println!(
        "available pen {}, ink {}, cap {}",
        available("pen"),
        available("ink"),
        available("cap")
    );
    println!("on hand {}", items[0].on_hand);
    println!(
        "orders for pen {}, amount {}",
        orders::count(&wanted, "pen"),
        wanted[0].amount
    );
    println!(
        "can fill 6 {}, 7 {}",
        yes(orders::can_fill(&items, &orders::order("pen", 6))),
        yes(orders::can_fill(&items, &orders::order("pen", 7)))
    );
    println!(
        "missing pen {}, ink {}",
        reorder::missing(&items, &wanted, "pen"),
        reorder::missing(&items, &wanted, "ink")
    );
    print!("{}", report::lines(&items, &wanted));
    print!("{}", report::table(&items));
}
