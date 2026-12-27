use std::fmt::{self, Display, Formatter};

/// What a worker did, and how many jobs it did not start.
pub struct Summary {
    pub left: i64,
    pub done: Vec<i64>,
}

impl Display for Summary {
    fn fmt(&self, out: &mut Formatter) -> fmt::Result {
        write!(out, "done [")?;
        for (index, id) in self.done.iter().enumerate() {
            let space = if index == 0 { "" } else { " " };
            write!(out, "{space}{id}")?;
        }
        write!(out, "], left {}", self.left)
    }
}

pub fn text(summary: &Summary) -> String {
    summary.to_string()
}
