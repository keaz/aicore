use quotes::quote::{self, Line};
use quotes::{archive, prices};
use std::fs;

fn yes(is_so: bool) -> &'static str {
    if is_so { "yes" } else { "no" }
}

fn line(name: &str, pieces: i64) -> Line {
    Line {
        name: name.to_string(),
        pieces,
    }
}

fn last_line(path: &str) -> String {
    match fs::read_to_string(path) {
        Ok(text) => text.lines().last().unwrap_or_default().to_string(),
        Err(_) => "no file".to_string(),
    }
}

fn main() {
    let _ = fs::write("hidden.txt", "pen 100\nbox 350\n");
    let list = prices::load("hidden.txt");
    let _ = fs::remove_file("hidden.txt");
    let _ = fs::remove_file("prices.txt");
    println!("prices {}", list.len());
    let lines = [line("pen", 9), line("pen", 10), line("box", 1)];
    println!("without the file: total {}", quote::total(&list, &lines));
    let text = quote::text(&list, &lines);
    print!("{text}");
    println!("nothing {}", quote::total(&[], &lines));
    let first = archive::save("hidden/deep", 31, &text);
    println!(
        "saved {}: {}",
        yes(first),
        last_line("hidden/deep/quote-31.txt")
    );
    let second = archive::save("hidden/deep", 31, "short\n");
    println!(
        "again {}: {}",
        yes(second),
        last_line("hidden/deep/quote-31.txt")
    );
    let _ = fs::write("hidden.txt", "a file");
    println!(
        "a file is no folder: {}",
        yes(archive::save("hidden.txt", 31, &text))
    );
}
