use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

fn answer(line: &str) -> String {
    let mut parts = line.trim().split(' ');
    let number = |text: Option<&str>| text.and_then(|t| t.parse().ok()).unwrap_or(0i64);
    match parts.next() {
        Some("ADD") => {
            let (a, b) = (parts.next(), parts.next());
            format!("{}\n", number(a) + number(b))
        }
        Some("ECHO") => format!("{}\n", parts.next().unwrap_or("")),
        _ => "ERROR\n".to_string(),
    }
}

fn serve(listener: &TcpListener) -> i64 {
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_nodelay(true).unwrap();
    let mut buffer = [0; 256];
    let mut served = 0;
    while let Ok(size) = stream.read(&mut buffer) {
        if size == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&buffer[..size]);
        stream.write_all(answer(&line).as_bytes()).unwrap();
        served += 1;
    }
    served
}

fn ask(address: SocketAddr, count: i64) -> usize {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_nodelay(true).unwrap();
    let mut buffer = [0; 256];
    let mut size = 0;
    for i in 0..count {
        let request = if i % 2 == 0 {
            format!("ADD {i} 17\n")
        } else {
            format!("ECHO text{i}\n")
        };
        stream.write_all(request.as_bytes()).unwrap();
        size += stream.read(&mut buffer).unwrap();
    }
    size
}

fn main() {
    let listener = Arc::new(TcpListener::bind("127.0.0.1:0").unwrap());
    let address = listener.local_addr().unwrap();
    let mut servers = Vec::new();
    let mut clients = Vec::new();
    for _ in 0..4 {
        let mine = Arc::clone(&listener);
        servers.push(thread::spawn(move || serve(&mine)));
        clients.push(thread::spawn(move || ask(address, 10_000)));
    }
    let size: usize = clients
        .into_iter()
        .map(|client| client.join().unwrap())
        .sum();
    let served: i64 = servers
        .into_iter()
        .map(|server| server.join().unwrap())
        .sum();
    println!("{served} {size}");
}
