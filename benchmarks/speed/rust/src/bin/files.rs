use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

fn run(path: &Path) -> io::Result<String> {
    let mut out = BufWriter::new(File::create(path)?);
    for i in 0..200_000 {
        writeln!(out, "{i},name{},{}", i % 100, i * 3)?;
    }
    out.flush()?;
    drop(out);
    let mut sum = 0;
    let mut lines = 0;
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        let mut cells = line.split(',').skip(1);
        let name = cells.next().unwrap_or("");
        sum += cells.next().and_then(|cell| cell.parse().ok()).unwrap_or(0) + name.len();
        lines += 1;
    }
    let whole = fs::read_to_string(path)?;
    let nines = whole.lines().filter(|line| line.ends_with('9')).count();
    fs::remove_file(path)?;
    Ok(format!("{lines} {sum} {nines}"))
}

fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("speed-{}", std::process::id()));
    println!("{}", run(&path)?);
    Ok(())
}
