struct Body {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    mass: f64,
}

fn energy(bodies: &[Body]) -> f64 {
    let mut sum = 0.0;
    for (i, a) in bodies.iter().enumerate() {
        sum += 0.5 * a.mass * (a.vx * a.vx + a.vy * a.vy + a.vz * a.vz);
        for b in &bodies[i + 1..] {
            let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
            sum -= a.mass * b.mass / (dx * dx + dy * dy + dz * dz).sqrt();
        }
    }
    sum
}

fn step(bodies: &mut [Body], dt: f64) {
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            let dx = bodies[i].x - bodies[j].x;
            let dy = bodies[i].y - bodies[j].y;
            let dz = bodies[i].z - bodies[j].z;
            let square = dx * dx + dy * dy + dz * dz;
            let force = dt / (square * square.sqrt());
            let mi = bodies[i].mass * force;
            let mj = bodies[j].mass * force;
            bodies[i].vx -= dx * mj;
            bodies[i].vy -= dy * mj;
            bodies[i].vz -= dz * mj;
            bodies[j].vx += dx * mi;
            bodies[j].vy += dy * mi;
            bodies[j].vz += dz * mi;
        }
    }
    for body in bodies {
        body.x += dt * body.vx;
        body.y += dt * body.vy;
        body.z += dt * body.vz;
    }
}

fn body(place: [f64; 3], speed: [f64; 3], mass: f64) -> Body {
    let ([x, y, z], [vx, vy, vz]) = (place, speed);
    Body {
        x,
        y,
        z,
        vx,
        vy,
        vz,
        mass,
    }
}

fn main() {
    let mut bodies = vec![
        body([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 39.47),
        body([4.84, -1.16, -0.10], [0.6, 2.8, -0.02], 0.037),
        body([8.34, 4.12, -0.4], [-1.01, 1.8, 0.008], 0.011),
        body([12.89, -15.11, -0.22], [1.08, 0.86, -0.01], 0.0017),
        body([15.37, -25.9, 0.179], [0.979, 0.594, -0.034], 0.002),
    ];
    for _ in 0..1_000_000 {
        step(&mut bodies, 0.01);
    }
    println!("{}", (energy(&bodies) * 1000000.0).round() as i64);
}
