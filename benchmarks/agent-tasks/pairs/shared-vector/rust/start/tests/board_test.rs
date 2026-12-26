use board::{cards, sprint};

#[test]
fn a_done_card_says_so() {
    let list = [cards::card("a", 1, false), cards::card("b", 2, true)];
    assert_eq!(cards::text(&list), "a 1, b 2 done");
}

#[test]
fn a_history_starts_empty() {
    assert_eq!(sprint::text(&sprint::no_history()), "");
}
