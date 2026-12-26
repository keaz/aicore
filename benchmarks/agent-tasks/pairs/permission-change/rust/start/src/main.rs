use quotes::archive;
use quotes::quote::{self, Line};

fn main() {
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
    print!("{}", quote::text("prices.txt", &lines));
    println!("file {}", archive::file_name(7));
}
