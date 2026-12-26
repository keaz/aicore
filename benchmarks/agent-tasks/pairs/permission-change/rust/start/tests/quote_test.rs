use quotes::{archive, prices};

#[test]
fn a_line_without_a_price_does_not_count() {
    let list = prices::parse("pen 120\n\nink\ncap much\nbox 7");
    assert_eq!(list.len(), 2);
    assert_eq!(prices::cents_of(&list, "box"), 7);
    assert_eq!(prices::cents_of(&list, "ink"), 0);
}

#[test]
fn each_quote_has_a_file_of_its_own() {
    assert_eq!(archive::file_name(12), "quote-12.txt");
}
