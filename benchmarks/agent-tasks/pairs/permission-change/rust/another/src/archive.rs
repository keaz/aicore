use std::fs::{File, create_dir_all};
use std::io::{self, Write};

/// The name of the file for the quote with this number.
pub fn file_name(number: i64) -> String {
    format!("quote-{number}.txt")
}

pub fn yes(is_so: bool) -> &'static str {
    if is_so { "yes" } else { "no" }
}

fn write(folder: &str, number: i64, text: &str) -> io::Result<()> {
    create_dir_all(folder)?;
    let mut file = File::create(format!("{folder}/{}", file_name(number)))?;
    file.write_all(text.as_bytes())
}

/// Puts a quote into its file. `false` when the folder or the file cannot be made.
pub fn save(folder: &str, number: i64, text: &str) -> bool {
    write(folder, number, text).is_ok()
}
