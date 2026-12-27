use stockroom::stock::Item;
use stockroom::{orders, report, stock};

fn shelves() -> Vec<Item> {
    vec![
        stock::item("pen", 5),
        stock::item("ink", 2),
        stock::item("pen", 1),
    ]
}

#[test]
fn pieces_of_all_shelves_count() {
    assert_eq!(stock::available(&shelves(), "pen"), 6);
    assert_eq!(stock::available(&shelves(), "cap"), 0);
}

#[test]
fn an_order_needs_enough_pieces() {
    assert!(orders::can_fill(&shelves(), &orders::order("pen", 6)));
    assert!(!orders::can_fill(&shelves(), &orders::order("pen", 7)));
}

#[test]
fn the_table_has_a_line_for_each_shelf() {
    let items = [Item {
        name: "ink".to_string(),
        on_hand: 2,
    }];
    assert_eq!(report::table(&items), "name,amount\nink,2\n");
}
