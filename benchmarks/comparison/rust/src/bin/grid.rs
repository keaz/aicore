fn matrix(size: usize, seed: usize) -> Vec<Vec<f64>> {
    (0..size)
        .map(|i| (0..size).map(|j| ((i * seed + j) % 10) as f64).collect())
        .collect()
}

fn product(a: &[Vec<f64>], b: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let mut out = Vec::new();
    for i in 0..a.len() {
        let mut row = Vec::new();
        for j in 0..b[0].len() {
            let mut sum = 0.0;
            for k in 0..b.len() {
                sum += a[i][k] * b[k][j];
            }
            row.push(sum);
        }
        out.push(row);
    }
    out
}

/// How many changes make `a` from `b`, with a table of rows.
fn distance(a: &[u8], b: &[u8]) -> i64 {
    let mut table: Vec<Vec<i64>> = Vec::new();
    for i in 0..=a.len() {
        let mut row = Vec::new();
        for j in 0..=b.len() {
            row.push(if i == 0 {
                j as i64
            } else if j == 0 {
                i as i64
            } else {
                0
            });
        }
        table.push(row);
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let change = i64::from(a[i - 1] != b[j - 1]);
            table[i][j] = (table[i - 1][j] + 1)
                .min(table[i][j - 1] + 1)
                .min(table[i - 1][j - 1] + change);
        }
    }
    table[a.len()][b.len()]
}

fn main() {
    let c = product(&matrix(300, 3), &matrix(300, 7));
    let trace: f64 = (0..c.len()).map(|i| c[i][i]).sum();
    let a = "the quick brown fox ".repeat(100);
    let b = "a lazy dog jumps ".repeat(120);
    println!("{trace:?} {}", distance(a.as_bytes(), b.as_bytes()));
}
