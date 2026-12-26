fn main() {
    let mut total = 0;
    for round in 0..300 {
        let mut parts: Vec<String> = Vec::new();
        for i in 0..2000 {
            parts.push(format!("item-{i}-{round}"));
        }
        let line = parts.join(",");
        // `string.split` gives texts of their own, so this does too.
        let words: Vec<String> = line.split(',').map(str::to_string).collect();
        for word in &words {
            if word.ends_with('9') {
                total += word.to_uppercase().chars().count();
            }
        }
    }
    println!("{total}");
}
