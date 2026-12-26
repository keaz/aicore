#[allow(dead_code)]
struct Vector {
    x: f64,
    y: f64,
    z: f64,
}

#[allow(dead_code)]
enum Op {
    Add(i64),
    Mul(i64),
    Xor(i64),
    Swap,
    Compare(Vector),
    Jump(i64, i64),
    Text(String),
}

fn step(op: &Op, value: i64) -> i64 {
    match op {
        Op::Add(n) => value + n,
        Op::Mul(n) => value * n % 1000003,
        Op::Xor(n) => value ^ n,
        Op::Swap => value + 1,
        Op::Compare(v) => value + if v.x > v.y { 1 } else { 2 },
        Op::Jump(from, to) => value + from - to,
        Op::Text(_) => value + 3,
    }
}

fn main() {
    let ops = vec![
        Op::Add(5),
        Op::Mul(7),
        Op::Xor(9),
        Op::Swap,
        Op::Compare(Vector {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        }),
        Op::Jump(4, 1),
        Op::Text("abc".to_string()),
    ];
    let mut value = 1;
    for i in 0..30_000_000 {
        value = step(&ops[i % 7], value);
    }
    println!("{value}");
}
