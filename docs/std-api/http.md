# `std.http` Client

`std.http` provides both HTTP message/validation builders and a keep-alive HTTP/1.1 + HTTPS client.

## Quick start

One-shot calls open a connection with `Connection: close` and clean it up before returning:

```aic
import std.http;
import std.io;

fn main() -> Int effects { io, net, time } capabilities { io, net, time } {
    match http.get("https://example.com/") {
        Ok(resp) => {
            println_str(f"{resp.status}: {resp.reason}");
            0
        },
        Err(err) => {
            eprint_str(http.http_client_error_name(err));
            1
        },
    }
}
```

Available one-shot functions:

- `http.get(url)`
- `http.post(url, body, content_type)`
- `http.put(url, body, content_type)`
- `http.delete(url)`
- `http.send(method, url, headers, body)`
- `http.send_with_config(method, url, headers, body, config)`

## Keep-alive connection pooling

Use `HttpClient` to reuse open HTTP/HTTPS connections across requests to the same origin (`scheme://host:port`):

```aic
import std.http;
import std.io;

fn fetch_pair(base: String) -> Int effects { io, net, time } capabilities { io, net, time } {
    let mut client = http.new_client();
    let r1 = http.client_get(client, f"{base}/one");
    client = r1.0;
    let r2 = http.client_get(client, f"{base}/two");
    client = r2.0;
    let _closed = http.close_client(client);
    0
}
```

Available pooled functions:

- `http.new_client()` / `http.new_client_with_config(config)`
- `http.client_get(client, url)`
- `http.client_post(client, url, body, content_type)`
- `http.client_put(client, url, body, content_type)`
- `http.client_delete(client, url)`
- `http.client_send(client, method, url, headers, body)`
- `http.client_idle_count(client)`
- `http.close_client(client)`

Each pooled call returns `(HttpClient, Result[HttpResponseView, HttpClientError])` so single-owner `ByteStream` handles move cleanly without copies. If a reused idle connection was silently closed by the peer before any response byte arrived, the client retries once on a fresh connection.

## Configuration (`HttpClientConfig`)

| Field | Default | Meaning |
|---|---|---|
| `timeout_ms` | `10000` | Total deadline covering connect, send, receive, and redirects |
| `max_redirects` | `10` | Maximum redirect hops before returning `TooManyRedirects` |
| `max_response_bytes` | `16777216` | Maximum header or body bytes before returning `ResponseTooLarge` |
| `max_idle_per_origin` | `4` | Idle keep-alive connections kept per origin |
| `max_idle_total` | `16` | Total idle keep-alive connections across all origins |
| `idle_timeout_ms` | `60000` | Maximum idle age before a pooled connection is closed |
| `verify_tls` | `true` | Verify server certificates and hostname (uses `std.tls`) |
| `ca_cert_path` | `None()` | Optional custom CA bundle path |
| `user_agent` | `"aicore-http/0.1"` | Default `User-Agent` header when not provided by caller |

## Protocol behavior

- **Framing:** Supports `Content-Length`, `Transfer-Encoding: chunked` (with chunk extensions and trailers), close-delimited `HTTP/1.0` bodies, and body-less `HEAD`/`204`/`304`/`1xx` responses. Skips `100 Continue` and other non-`101` `1xx` responses. Rejects responses that combine `Content-Length` with `Transfer-Encoding: chunked`.
- **Redirects:** Follows `301`, `302`, `303`, `307`, and `308`, resolving relative `Location` targets. Rewrites `303` (non-`HEAD`) and `301`/`302` `POST` redirects to `GET` without payload headers. Strips `Authorization`, `Cookie`, and `Proxy-Authorization` on cross-origin redirects.
- **Header safety:** Validates outgoing request headers with `http.validate_header` to reject CR/LF injection. `Content-Length` uses byte length (`bytes.byte_len`), not UTF-8 codepoint count.
- **Helpers:** `http.response_header(resp, name)` (case-insensitive lookup), `http.is_success(resp)` (`200..=299`), and `http.http_client_error_name(err)`.
- **Limitations:** `std.tls` connect/handshake is synchronous (blocking on the calling task/thread). Use `std.concurrent.spawn` to run multiple HTTPS requests in parallel. Only `http` and `https` schemes are supported; HTTP/2 and automatic gzip decompression are not implemented.

