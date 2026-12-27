struct User {
    name: String,
    tags: Vec<String>,
}

fn count(users: &[User]) -> i64 {
    let mut total = 0;
    for user in users {
        let name = &user.name;
        total += name.len() as i64;
        for tag in &user.tags {
            total += tag.len() as i64;
        }
    }
    total
}

fn main() {
    let mut users = Vec::new();
    for i in 0..3000 {
        users.push(User {
            name: format!("user {i}"),
            tags: vec![format!("t{i}"), format!("u{i}")],
        });
    }
    let mut total = 0;
    for _ in 0..6000 {
        total += count(&users);
    }
    println!("{total}");
}
