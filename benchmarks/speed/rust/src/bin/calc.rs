enum Expr {
    Number(i64),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Negate(Box<Expr>),
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> u8 {
        self.text.get(self.at).copied().unwrap_or(0)
    }

    /// Skips one byte, and the spaces after it.
    fn skip(&mut self) {
        self.at += 1;
        self.spaces();
    }

    fn spaces(&mut self) {
        while self.peek() == b' ' {
            self.at += 1;
        }
    }

    fn sum(&mut self) -> Expr {
        let mut left = self.product();
        loop {
            let sign = self.peek();
            if sign != b'+' && sign != b'-' {
                return left;
            }
            self.skip();
            let right = Box::new(self.product());
            left = if sign == b'+' {
                Expr::Add(Box::new(left), right)
            } else {
                Expr::Sub(Box::new(left), right)
            };
        }
    }

    fn product(&mut self) -> Expr {
        let mut left = self.atom();
        while self.peek() == b'*' {
            self.skip();
            left = Expr::Mul(Box::new(left), Box::new(self.atom()));
        }
        left
    }

    fn atom(&mut self) -> Expr {
        match self.peek() {
            b'(' => {
                self.skip();
                let inner = self.sum();
                self.skip();
                inner
            }
            b'-' => {
                self.skip();
                Expr::Negate(Box::new(self.atom()))
            }
            _ => {
                let mut value = 0;
                while self.peek().is_ascii_digit() {
                    value = value * 10 + i64::from(self.peek()) - 48;
                    self.at += 1;
                }
                self.spaces();
                Expr::Number(value)
            }
        }
    }
}

fn eval(expr: &Expr) -> i64 {
    match expr {
        Expr::Number(value) => *value,
        Expr::Add(left, right) => eval(left) + eval(right),
        Expr::Sub(left, right) => eval(left) - eval(right),
        Expr::Mul(left, right) => eval(left) * eval(right) % 1000003,
        Expr::Negate(inner) => -eval(inner),
    }
}

fn main() {
    let mut total = 0;
    for i in 0..200_000i64 {
        let text = format!(
            "({i} + {}) * -(3 - {}) + 12 * ({} - 4 * 2)",
            i % 17,
            i % 5,
            i % 100
        );
        let mut parser = Parser {
            text: text.as_bytes(),
            at: 0,
        };
        total = (total + eval(&parser.sum())) % 1000000007;
    }
    println!("{total}");
}
