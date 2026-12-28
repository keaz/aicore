fn main() {
 let mut items:Vec<i64>=Vec::new();
 for i in 0..3000 {items.push(i)}
 for _ in 0..30000 {for i in 0..3000 {items[i]=items[i]+1;}}
 let mut sum = 0i64; for x in items {sum+=x;} println!("{sum}");
}
