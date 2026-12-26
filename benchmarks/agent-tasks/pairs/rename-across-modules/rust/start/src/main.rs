use stockroom::{orders, report, stock};

fn main() {
    let items = [
        stock::item("pen", 5),
        stock::item("ink", 2),
        stock::item("pen", 1),
    ];
    let wanted = [
        orders::order("pen", 4),
        orders::order("pen", 4),
        orders::order("ink", 1),
    ];
    print!("{}", report::lines(&items, &wanted));
    print!("{}", report::table(&items));
}
