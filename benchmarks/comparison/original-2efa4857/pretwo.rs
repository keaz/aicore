fn main(){
 let mut v:Vec<i64>=Vec::with_capacity(4000000);for i in 0..4000000 {v.push(i)}
 let original=v.clone();
 v[0]=123;
 println!("{}",original[0]+v[0]+v[3999999]);
}
