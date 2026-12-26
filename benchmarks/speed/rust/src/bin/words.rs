use std::collections::HashMap;

fn text_of(lines: usize) -> String {
    let stems = [
        "River", "stone", "Light", "garden", "winter", "Paper", "music", "silver",
    ];
    let mut x = 12345i64;
    let mut parts = Vec::new();
    for _ in 0..lines {
        let mut words = Vec::new();
        for _ in 0..10 {
            x = (x * 1103515245 + 12345) % 2147483648;
            let stem = stems[(x / 65536 % 8) as usize];
            words.push(format!("{stem}{}", x / 1024 % 500));
        }
        parts.push(words.join(" "));
    }
    parts.join("\n")
}

fn main() {
    let text = text_of(60_000);
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut total = 0;
    for line in text.lines() {
        for word in line.trim().to_lowercase().split(' ') {
            // A key is made only for a new word.
            match counts.get_mut(word) {
                Some(count) => *count += 1,
                None => {
                    counts.insert(word.to_string(), 1);
                }
            }
            total += 1;
        }
    }
    let mut sorted: Vec<(String, i64)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut sum = 0;
    for (i, (key, value)) in sorted.iter().enumerate() {
        sum = (sum * 31 + value * i as i64 + key.len() as i64) % 1000003;
    }
    println!(
        "{total} {} {} {} {sum}",
        sorted.len(),
        sorted[0].0,
        sorted[0].1
    );
}
