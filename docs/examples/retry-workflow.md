# Retry Workflow (IO)

A call that can fail for a short time, such as a connection to a server that starts, gets a few tries with waiting times between them. Two ways do this.

## With the package `retry`

<https://github.com/keaz/aicore-retry> has `retry` with waits that grow and a random part, and `with_timeout`. The module was `std.retry` before ([#555](https://github.com/keaz/aicore/issues/555)). What a program with `std.retry` has to change is in [Migration](../io-migration.md#15-pools-and-retries-are-packages).

```toml
[dependencies]
retry = { git = "https://github.com/keaz/aicore-retry", tag = "v0.1.0" }
```

## With a loop

For one place in a program, a loop is enough:

```liyana
import std.io;
import std.net;
import std.time;

fn connect(address: String, tries: Int) -> Result[TcpStream, NetError] effects { net, time } capabilities { net, time } {
    let mut wait_ms = 25;
    for _ in 1..tries {
        match tcp_connect(address, 1000) {
            Ok(stream) => return Ok(stream),
            Err(InvalidInput) => return Err(InvalidInput()),
            Err(_) => sleep_ms(wait_ms),
        }
        wait_ms = wait_ms * 2;
    }
    tcp_connect(address, 1000)
}

fn main() -> Int effects { io, net, time } capabilities { io, net, time } {
    match connect("127.0.0.1:9", 3) {
        Ok(_) => println_str("connected"),
        Err(_) => println_str("gave up"),
    }
    0
}
```

## Rules

1. Try again only after an error that can go away. An `InvalidInput` stays.
2. Give each try a limit of its own, as `tcp_connect` has it. A wait around the call does not stop it.
3. Repeat only what can run twice. A request that was lost on the way back did its work already.

`examples/io/postgres_tls_scram_reference.liy` has such a loop, with a limit for the whole flow.
