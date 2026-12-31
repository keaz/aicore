//! `TlsServer` of `std.tls` (#749, #750, #755): one value for many connections, clients with and
//! without a certificate, sessions that continue, and what a server learns about its client. The
//! clients are `openssl s_client`, with TLS 1.2 and TLS 1.3.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tempfile::TempDir;

mod support;

/// `server <check> <seconds of a session> <certificate> <issuer of clients> <clients>`. Each client
/// has a task, and all tasks have one `TlsServer`. The server prints a line for each client.
const SERVER: &str = r#"
import std.bytes;
import std.concurrent;
import std.crypto;
import std.env;
import std.fs;
import std.io;
import std.net;
import std.option;
import std.result;
import std.string;
import std.tls;
import std.traits;
import std.vec;

fn arg(index: Int) -> String effects { env } capabilities { env } {
    env.arg_at(index).unwrap_or("")
}
fn file(name: String) -> String effects { fs } capabilities { fs } {
    fs.read_text(name).unwrap_or("")
}
fn check_of(name: String) -> TlsClientCheck {
    match name { "optional" => OptionalClientCheck, "required" => RequiredClientCheck, _ => NoClientCheck }
}

fn shown(client: TlsStream) -> String effects { fs, net } capabilities { fs, net } {
    let certificate = match tls.tls_peer_certificate(client) {
        Ok(Some(der)) => {
            let _written = fs.write_bytes("peer.der", der);
            "a certificate"
        },
        Ok(None) => "no certificate",
        Err(e) => e.debug(),
    };
    let name = match tls.tls_peer_name(client) {
        Ok(Some(parts)) => string.join(parts.map_vec(|part: TlsNamePart| -> String { f"{part.group}:{part.kind}={part.value}" }), "|"),
        Ok(None) => "no name",
        Err(e) => e.debug(),
    };
    let secret = match tls.tls_export(client, "EXPORTER-Channel-Binding", None, 32) {
        Ok(data) => crypto.hex_encode(data),
        Err(e) => e.debug(),
    };
    let session = if tls.tls_session_reused(client).unwrap_or(false) { "Reused" } else { "New" };
    f"{session}, {certificate}, {name}, {secret}"
}

fn serve(settings: Arc[TlsServer], takes: Receiver[TcpStream]) -> ()
    effects { concurrency, fs, io, net } capabilities { concurrency, fs, io, net }
{
    let Ok(stream) = concurrent.recv(takes) else { return };
    let Ok(server) = concurrent.arc_get(settings) else { return };
    match tls.tls_server_accept(server, stream, 20000) {
        Ok(client) => {
            println_str(shown(client));
            io.flush_stdout();
            let _sent = tls.tls_send(client, "hello\n");
        },
        Err(e) => {
            println_str(e.debug());
            io.flush_stdout();
        },
    };
}

fn main() -> Int effects { concurrency, env, fs, io, net } capabilities { concurrency, env, fs, io, net } {
    let certificate = arg(3);
    let mut config = tls.tls_server_config(file(f"{certificate}.pem"), file(f"{certificate}.key"));
    config.client_check = check_of(arg(1));
    config.session_seconds = string.parse_int(arg(2)).unwrap_or(-1);
    if arg(4) != "" { config.client_ca_pem = Some(file(arg(4))); };
    let server = match tls.tls_server(config) {
        Ok(server) => server,
        Err(e) => { println_str(e.debug()); return 0 },
    };
    let Ok(shared) = concurrent.try_arc_new(server) else { return 2 };
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return 3 };
    println_str(net.tcp_local_addr(listener).unwrap_or(""));
    io.flush_stdout();
    let mut tasks: Vec[Task[()]] = [];
    for _ in 0..string.parse_int(arg(5)).unwrap_or(0) {
        let Ok(stream) = net.tcp_accept(listener, 60000) else { return 4 };
        let Ok((gives, takes)) = concurrent.try_buffered_channel::[TcpStream](1) else { return 5 };
        let Ok(settings) = concurrent.try_arc_clone(shared) else { return 6 };
        let _sent = concurrent.send(gives, stream);
        let Ok(task) = concurrent.try_spawn(|| -> () { serve(settings, takes) }) else { return 7 };
        tasks = tasks.push(task);
    };
    for task in tasks { let _done = concurrent.join_value(task); };
    0
}
"#;

const CA: &str = "[ca]\ndefault_ca=own\n[own]\ndir=.\ndatabase=index.txt\nnew_certs_dir=.\n\
    rand_serial=yes\ndefault_md=sha256\npolicy=any\nemail_in_dn=yes\n[any]\n\
    commonName=supplied\n[req]\ndistinguished_name=empty\noid_section=own_types\n[own_types]\n\
    special=1.3.6.1.4.1.99999.1\n[empty]\n";

/// The client whose name has each character that the form with `/` and `=` cannot show.
const NAME: &str = r"/C=US/O=A\/B=C\+D, Ünï/special=x=1/CN=first+UID=u1/CN=last";
const NAME_PARTS: &str =
    "0:C=US|1:O=A/B=C+D, Ünï|2:1.3.6.1.4.1.99999.1=x=1|3:CN=first|3:UID=u1|4:CN=last";

fn openssl(dir: &Path, args: &[&str]) {
    let made = Command::new("openssl").current_dir(dir).args(args).output();
    let made = made.expect("run openssl");
    assert!(made.status.success(), "{args:?}: {made:?}");
}

fn issuer(dir: &Path, name: &str) {
    let (key, pem) = (format!("{name}.key"), format!("{name}.pem"));
    let subject = format!("/CN={name}");
    let args = [
        "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "8",
    ];
    let files = ["-subj", &subject, "-keyout", &key, "-out", &pem];
    openssl(dir, &[&args[..], &files[..]].concat());
}

/// A certificate from `issuer` that is valid from the year 2020 until `end`.
fn certificate(dir: &Path, name: &str, subject: &str, issuer: &str, end: &str) {
    let (key, request, pem) = (
        format!("{name}.key"),
        format!("{name}.csr"),
        format!("{name}.pem"),
    );
    let args = ["req", "-config", "ca.cnf", "-newkey", "rsa:2048", "-nodes"];
    let files = ["-utf8", "-subj", subject, "-keyout", &key, "-out", &request];
    openssl(dir, &[&args[..], &files[..]].concat());
    // `openssl ca` knows both dates in each version, and `openssl x509` only since 3.4.
    let (issuer_key, issuer_pem) = (format!("{issuer}.key"), format!("{issuer}.pem"));
    let args = [
        "ca",
        "-batch",
        "-config",
        "ca.cnf",
        "-preserveDN",
        "-notext",
    ];
    let by = ["-cert", &issuer_pem, "-keyfile", &issuer_key];
    let dates = ["-startdate", "20200101000000Z", "-enddate", end];
    let policy = ["-policy", "policy_any", "-in", &request, "-out", &pem];
    openssl(dir, &[&args[..], &by[..], &dates[..], &policy[..]].concat());
}

/// The certificates and the program, for all tests.
fn folder() -> &'static Path {
    static FOLDER: OnceLock<TempDir> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            support::corpus::for_all_tests("folder", || {
                let dir = tempfile::tempdir().expect("tempdir");
                let path = dir.path();
                let policy = "[policy_any]\ncountryName=optional\norganizationName=optional\n\
                              commonName=supplied\nuserId=optional\nspecial=optional\n";
                let oids = "oid_section=own_types\n";
                std::fs::write(path.join("ca.cnf"), format!("{oids}{CA}{policy}")).expect("write");
                std::fs::write(path.join("index.txt"), "").expect("write");
                issuer(path, "issuer");
                issuer(path, "stranger");
                let late = "20491231000000Z";
                certificate(path, "server", "/CN=localhost", "issuer", late);
                certificate(path, "client", NAME, "issuer", late);
                certificate(path, "unknown", "/CN=unknown", "stranger", late);
                certificate(path, "expired", "/CN=old", "issuer", "20200201000000Z");
                std::fs::write(path.join("main.aic"), SERVER).expect("write the server");
                let built = Command::new(support::liyana())
                    .args(["build", "main.aic", "-o", "server"])
                    .current_dir(path)
                    .output()
                    .expect("run aic");
                assert!(
                    built.status.success(),
                    "{}",
                    String::from_utf8_lossy(&built.stdout)
                );
                dir
            })
        })
        .path()
}

struct Server {
    process: Child,
    lines: BufReader<ChildStdout>,
    address: String,
    dir: PathBuf,
}

impl Server {
    /// Starts the server in a folder of its own. Without a server, `address` is the error.
    fn start(check: &str, seconds: &str, certificate: &str, clients: usize) -> (Self, TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        for file in std::fs::read_dir(folder()).expect("read") {
            let file = file.expect("an entry");
            let name = file.file_name();
            if name.to_string_lossy().ends_with(".pem") || name.to_string_lossy().ends_with(".key")
            {
                std::fs::copy(file.path(), dir.path().join(name)).expect("copy");
            }
        }
        let issuer = if check == "none" { "" } else { "issuer.pem" };
        let mut process = Command::new(folder().join("server"))
            .args([check, seconds, certificate, issuer, &clients.to_string()])
            .current_dir(dir.path())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the server");
        let lines = BufReader::new(process.stdout.take().expect("the output"));
        let mut server = Self {
            process,
            lines,
            address: String::new(),
            dir: dir.path().to_path_buf(),
        };
        server.address = server.line();
        (server, dir)
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.lines.read_line(&mut line).expect("read a line");
        line.trim_end().to_string()
    }

    fn client(&self, args: &[&str]) -> Command {
        let mut client = Command::new("openssl");
        client
            .args(["s_client", "-connect", &self.address, "-CAfile"])
            .args(["issuer.pem", "-servername", "localhost", "-ign_eof"])
            .args(["-keymatexport", "EXPORTER-Channel-Binding"])
            .args(["-keymatexportlen", "32"])
            .args(args)
            .current_dir(&self.dir)
            .stdin(Stdio::null());
        client
    }

    /// Connects once. Returns the output of the client and the line of the server.
    fn connect(&mut self, args: &[&str]) -> (String, String) {
        let output = self.client(args).output().expect("run openssl");
        (text(&output), self.line())
    }

    fn end(mut self) {
        let status = self.process.wait().expect("wait");
        assert_eq!(status.code(), Some(0));
    }
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The line of `openssl` that starts with `start`, without it.
fn part<'a>(output: &'a str, start: &str) -> &'a str {
    let found = output.lines().find_map(|line| {
        line.trim()
            .strip_prefix(start)
            .map(|rest| rest.trim_start_matches(':').trim())
    });
    found.unwrap_or_else(|| panic!("no `{start}` in {output}"))
}

const OWN: [&str; 4] = ["-cert", "client.pem", "-key", "client.key"];

#[test]
fn a_server_can_ask_for_a_certificate_without_requiring_one() {
    for version in ["-tls1_2", "-tls1_3"] {
        let (mut server, _dir) = Server::start("optional", "7200", "server", 4);
        let (output, line) = server.connect(&[version]);
        assert!(output.contains("hello"), "{version}: {output}");
        assert!(
            line.starts_with("New, no certificate, no name, "),
            "{version}: {line}"
        );
        let (output, line) = server.connect(&[&[version][..], &OWN].concat());
        assert!(output.contains("hello"), "{version}: {output}");
        assert!(
            line.starts_with(&format!("New, a certificate, {NAME_PARTS}, ")),
            "{version}: {line}"
        );
        let wrong = ["-cert", "unknown.pem", "-key", "unknown.key"];
        let (output, line) = server.connect(&[&[version][..], &wrong].concat());
        assert!(!output.contains("hello"), "{version}: {output}");
        assert_eq!(line, "CertificateInvalid", "{version}");
        let old = ["-cert", "expired.pem", "-key", "expired.key"];
        let (output, line) = server.connect(&[&[version][..], &old].concat());
        assert!(!output.contains("hello"), "{version}: {output}");
        assert_eq!(line, "CertificateExpired", "{version}");
        server.end();
    }
}

#[test]
fn the_other_checks_let_nobody_or_everybody_in() {
    for version in ["-tls1_2", "-tls1_3"] {
        let (mut server, _dir) = Server::start("required", "7200", "server", 2);
        let (output, line) = server.connect(&[version]);
        assert!(!output.contains("hello"), "{version}: {output}");
        assert_eq!(line, "HandshakeFailed", "{version}");
        let (output, line) = server.connect(&[&[version][..], &OWN].concat());
        assert!(output.contains("hello"), "{version}: {output}");
        assert!(line.starts_with("New, a certificate"), "{version}: {line}");
        server.end();
        let (mut server, _dir) = Server::start("none", "7200", "server", 1);
        let (_, line) = server.connect(&[&[version][..], &OWN].concat());
        assert!(line.starts_with("New, no certificate"), "{version}: {line}");
        server.end();
    }
}

/// What the server learns is what `openssl` knows about the client and the connection.
#[test]
fn the_certificate_and_the_exported_bytes_are_those_of_openssl() {
    let (mut server, dir) = Server::start("required", "7200", "server", 2);
    for version in ["-tls1_3", "-tls1_2"] {
        let (output, line) = server.connect(&[&[version][..], &OWN].concat());
        let exported = line.rsplit(", ").next().expect("the bytes");
        assert_eq!(exported.len(), 64, "{line}");
        assert_eq!(
            part(&output, "Keying material:").to_lowercase(),
            exported,
            "{version}"
        );
        let mut args = vec!["x509", "-in", "client.pem", "-outform", "DER"];
        args.extend(["-out", "own.der"]);
        openssl(dir.path(), &args);
        let read = |name: &str| std::fs::read(dir.path().join(name)).expect("read");
        assert_eq!(read("peer.der"), read("own.der"), "{version}");
    }
    server.end();
}

#[test]
fn a_client_continues_its_session_with_the_same_server_only() {
    let mut clients: Vec<(&str, &str, Vec<&str>)> = Vec::new();
    for version in ["-tls1_2", "-tls1_3"] {
        clients.push(("none", version, vec![version]));
        clients.push(("required", version, [&[version][..], &OWN].concat()));
    }
    for (check, version, args) in clients {
        let (mut server, dir) = Server::start(check, "7200", "server", 3);
        let (output, line) = server.connect(&[&args[..], &["-sess_out", "session"]].concat());
        assert!(output.contains("New, TLS"), "{version}: {output}");
        assert!(line.starts_with("New, "), "{version}: {line}");
        let certificate = if check == "none" {
            "no certificate, no name".to_string()
        } else {
            format!("a certificate, {NAME_PARTS}")
        };
        for _ in 0..2 {
            let (output, line) = server.connect(&[&args[..], &["-sess_in", "session"]].concat());
            assert!(output.contains("Reused, TLS"), "{version}: {output}");
            assert!(output.contains("hello"), "{version}: {output}");
            assert!(
                line.starts_with(&format!("Reused, {certificate}, ")),
                "{version}: {line}"
            );
        }
        server.end();

        // Another server, as after a change of the check. It has the same certificate.
        let (mut server, other) = Server::start("optional", "7200", "server", 1);
        std::fs::copy(dir.path().join("session"), other.path().join("session")).expect("copy");
        let (output, line) = server.connect(&[&args[..], &["-sess_in", "session"]].concat());
        assert!(output.contains("New, TLS"), "{version}: {output}");
        assert!(line.starts_with("New, "), "{version}: {line}");
        server.end();
    }
}

#[test]
fn a_server_can_have_no_sessions() {
    for version in ["-tls1_2", "-tls1_3"] {
        let (mut server, dir) = Server::start("none", "0", "server", 2);
        let (_, line) = server.connect(&[version, "-sess_out", "session"]);
        assert!(line.starts_with("New, "), "{version}: {line}");
        // The client of TLS 1.3 gets no ticket, so it writes no file.
        let session = dir.path().join("session");
        let args = if session.exists() {
            vec![version, "-sess_in", "session"]
        } else {
            vec![version]
        };
        let (output, line) = server.connect(&args);
        assert!(output.contains("New, TLS"), "{version}: {output}");
        assert!(line.starts_with("New, "), "{version}: {line}");
        server.end();
    }
}

/// The ticket is still good, and the certificate in it is not.
#[test]
fn a_session_does_not_outlive_the_certificate_of_the_client() {
    for version in ["-tls1_2", "-tls1_3"] {
        // A slow computer can need too long until the first connection.
        let done = [6, 20, 60].into_iter().any(|seconds| {
            let (mut server, dir) = Server::start("required", "7200", "server", 2);
            for file in ["ca.cnf", "index.txt"] {
                std::fs::copy(folder().join(file), dir.path().join(file)).expect("copy");
            }
            let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("time");
            let end = now.as_secs() + seconds;
            certificate(dir.path(), "short", "/CN=short", "issuer", &utc(end));
            let own = [version, "-cert", "short.pem", "-key", "short.key"];
            let (_, line) = server.connect(&[&own[..], &["-sess_out", "session"]].concat());
            if !line.starts_with("New, ") {
                assert_eq!(line, "CertificateExpired", "{version}");
                let _ = server.connect(&own);
                server.end();
                return false;
            }
            while SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("time")
                .as_secs()
                <= end + 1
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            let (_, line) = server.connect(&[&own[..], &["-sess_in", "session"]].concat());
            assert_eq!(line, "CertificateExpired", "{version}");
            server.end();
            true
        });
        assert!(done, "{version}");
    }
}

/// `seconds` since 1970 in the form of `openssl ca`.
fn utc(seconds: u64) -> String {
    let (days, rest) = (seconds / 86400, seconds % 86400);
    // The days since 1 March of the year 0 (Howard Hinnant, "chrono-compatible date algorithms").
    let shifted = days + 719_468;
    let (era, day_of_era) = (shifted / 146_097, shifted % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year_of_era + era * 400 + next;
    format!(
        "{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

#[test]
fn several_tasks_use_one_server_at_the_same_time() {
    let (mut server, _dir) = Server::start("optional", "7200", "server", 16);
    let clients: Vec<Child> = (0..16)
        .map(|index| {
            let version = ["-tls1_2", "-tls1_3"][index % 2];
            let mut client = if index % 4 < 2 {
                server.client(&[version])
            } else {
                server.client(&[&[version][..], &OWN].concat())
            };
            client
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("run openssl")
        })
        .collect();
    let mut with_certificate = 0;
    for _ in 0..16 {
        let line = server.line();
        assert!(line.starts_with("New, "), "{line}");
        with_certificate += usize::from(line.contains(NAME_PARTS));
    }
    assert_eq!(with_certificate, 8);
    for client in clients {
        let output = client.wait_with_output().expect("wait");
        assert!(text(&output).contains("hello"), "{output:?}");
    }
    server.end();
}

/// An error in the settings shows up before the first client comes.
#[test]
fn a_wrong_certificate_or_key_gives_no_server() {
    for (check, seconds, certificate, expected) in [
        ("none", "7200", "missing", "ProtocolError"),
        ("none", "-1", "server", "ProtocolError"),
        ("none", "604801", "server", "ProtocolError"),
    ] {
        let (server, _dir) = Server::start(check, seconds, certificate, 0);
        assert_eq!(server.address, expected, "{certificate} {seconds}");
        server.end();
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let copy = |from: &str, to: &str| {
        std::fs::copy(folder().join(from), dir.path().join(to)).expect("copy");
    };
    copy("server.pem", "mixed.pem");
    copy("client.key", "mixed.key");
    copy("server.pem", "server.pem");
    copy("server.key", "server.key");
    std::fs::write(dir.path().join("empty.pem"), "no certificate").expect("write");
    for (args, expected) in [
        (["none", "0", "mixed", "", "0"], "ProtocolError\n"),
        (["required", "0", "server", "", "0"], "ProtocolError\n"),
        (
            ["required", "0", "server", "empty.pem", "0"],
            "CertificateInvalid\n",
        ),
    ] {
        let output = Command::new(folder().join("server"))
            .args(args)
            .current_dir(dir.path())
            .output()
            .expect("run the server");
        assert_eq!(text(&output), expected, "{args:?}");
    }
}
