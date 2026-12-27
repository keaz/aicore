trait Shape {
    fn area(&self) -> f64;
    fn scaled(&self, factor: f64) -> Self;
}

trait Drawn {
    fn weight(&self) -> f64;
}

struct Circle {
    radius: f64,
}
struct Rect {
    width: f64,
    height: f64,
}
struct Triangle {
    base: f64,
    height: f64,
}

impl Shape for Circle {
    fn area(&self) -> f64 {
        self.radius * self.radius * 3.0
    }
    fn scaled(&self, factor: f64) -> Self {
        Circle {
            radius: self.radius * factor,
        }
    }
}

impl Shape for Rect {
    fn area(&self) -> f64 {
        self.width * self.height
    }
    fn scaled(&self, factor: f64) -> Self {
        Rect {
            width: self.width * factor,
            height: self.height * factor,
        }
    }
}

impl Drawn for Circle {
    fn weight(&self) -> f64 {
        self.area()
    }
}
impl Drawn for Rect {
    fn weight(&self) -> f64 {
        self.area()
    }
}
impl Drawn for Triangle {
    fn weight(&self) -> f64 {
        self.base * self.height * 0.5
    }
}

fn total<S: Shape>(shapes: &[S], factor: f64) -> f64 {
    let mut sum = 0.0;
    for shape in shapes {
        sum += shape.scaled(factor).area();
    }
    sum
}

fn main() {
    let mut drawn: Vec<Box<dyn Drawn>> = Vec::new();
    let mut circles = Vec::new();
    let mut rects = Vec::new();
    for i in 0..3000 {
        let size = f64::from(i % 7) + 1.0;
        circles.push(Circle { radius: size });
        rects.push(Rect {
            width: size,
            height: 2.0,
        });
        drawn.push(match i % 3 {
            0 => Box::new(Circle { radius: size }) as Box<dyn Drawn>,
            1 => Box::new(Rect {
                width: size,
                height: 2.0,
            }),
            _ => Box::new(Triangle {
                base: size,
                height: 4.0,
            }),
        });
    }
    let mut sum = 0.0;
    for round in 0..10000 {
        let factor = f64::from(round % 4) + 1.0;
        for one in &drawn {
            sum += one.weight();
        }
        sum += total(&circles, factor) + total(&rects, factor);
    }
    println!("{sum:?}");
}
