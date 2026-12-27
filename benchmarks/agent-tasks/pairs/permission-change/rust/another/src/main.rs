use quotes::quote::{self, Line};
use quotes::{archive, prices};

const NUMBER: i64 = 7;

fn main() {
    let price_list = prices::load("prices.txt");
    let lines = [
        Line {
            name: "pen".to_string(),
            pieces: 12,
        },
        Line {
            name: "ink".to_string(),
            pieces: 2,
        },
    ];
    let page = quote::text(&price_list, &lines);
    print!("{page}");
    println!("file {}", archive::file_name(NUMBER));
    let is_saved = archive::save("out", NUMBER, &page);
    println!("saved {}", archive::yes(is_saved));
}
