/// What a worker did.
pub struct Summary {
    pub done: Vec<i64>,
}

pub fn text(summary: &Summary) -> String {
    let numbers: Vec<String> = summary.done.iter().map(|id| id.to_string()).collect();
    format!("done [{}]", numbers.join(" "))
}
