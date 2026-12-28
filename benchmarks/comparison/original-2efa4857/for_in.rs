fn main() {
 let mut items:Vec<i64>=Vec::new();
 for i in 0..3000 {items.push(i)}
 let mut total=0i64;
 for round in 0i64..20000 {for item in &items {total=total+item%7+round%2}}
 println!("{total}");
}
