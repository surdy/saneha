//! The one line on standard error that tells a participant it has something
//! unread, after a verb that was about something else.
//!
//! An agent that read a message and did not start its wait again missed two
//! more for four hours, while using the channel in other ways. What is pinned
//! here is who is told and in what words, that standard output is untouched,
//! and that the asking can never cost a verb its answer or its exit code.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Output;
use std::time::{Duration, Instant};

mod support;

use saneha::api::{Message, MessageKind, NewMessage, DEFAULT_MESSAGE_LIMIT};
use support::{stdout_of, TestServer};

fn host() -> String {
    saneha::identity::host(saneha::store::HOST.max)
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// Runs a verb that has to work, and answers with what it said on standard
/// error.
fn said(server: &TestServer, args: &[&str]) -> String {
    let output = server.run(args);
    stdout_of(&args.join(" "), &output);
    stderr(&output)
}

/// `brisk-otter`, with alice and bob in it and both of them caught up.
fn two_caught_up() -> TestServer {
    let server = TestServer::start();
    server
        .remote()
        .create_channel(Some("brisk-otter"), None)
        .expect("create the channel");
    for name in ["alice", "bob"] {
        said(&server, &["join", "brisk-otter", "--as", name]);
    }
    for name in ["alice", "bob"] {
        said(&server, &["read", "brisk-otter", "--as", name]);
    }
    server
}

/// Two messages from bob that alice has not read: #3 and #4, after two joins.
fn alice_is_behind() -> TestServer {
    let server = two_caught_up();
    for body in ["first", "second"] {
        said(&server, &["send", "brisk-otter", body, "--as", "bob"]);
    }
    server
}

fn alices_notice() -> String {
    format!(
        "saneha: 2 unread in brisk-otter, latest #4 from bob@{} — \
         saneha read brisk-otter --as alice\n",
        host()
    )
}

#[test]
fn every_verb_that_touches_the_channel_says_what_is_unread() {
    let server = alice_is_behind();
    let directory = tempfile::tempdir().expect("temporary directory");
    let file = directory.path().join("notes.md");
    std::fs::write(&file, "notes").expect("write the file");
    let attached = server
        .remote()
        .upload_attachment("brisk-otter", &file)
        .expect("upload");
    let out = directory.path().join("fetched.md");
    let out = out.to_str().expect("a path");

    // The send is alice's own and the join is a system message, so neither
    // changes what she is told; the leave goes last because it is one too.
    for args in [
        vec!["participants", "brisk-otter"],
        vec!["fetch", "brisk-otter", &attached.id, "--out", out],
        vec!["send", "brisk-otter", "a reply"],
        vec!["join", "brisk-otter"],
        vec!["leave", "brisk-otter"],
    ] {
        let args = [args, vec!["--as", "alice"]].concat();
        assert_eq!(said(&server, &args), alices_notice(), "{args:?}");
    }

    // Leaving again changes nothing, so it says nothing more.
    assert_eq!(
        said(&server, &["leave", "brisk-otter", "--as", "alice"]),
        ""
    );
}

#[test]
fn a_read_and_a_wait_say_nothing_about_what_they_print() {
    let server = alice_is_behind();
    for args in [
        ["wait", "brisk-otter", "--timeout", "5", "--as", "alice"].as_slice(),
        &["read", "brisk-otter", "--all", "--as", "alice"],
        &["read", "brisk-otter", "--as", "alice"],
        // And once it has been read there is nothing to say.
        &["participants", "brisk-otter", "--as", "alice"],
    ] {
        assert_eq!(said(&server, args), "", "{args:?}");
    }
}

/// One page is all the notice asks for. When that fills there is more it has
/// not seen, so it names no latest rather than naming one that is not.
#[test]
fn a_backlog_longer_than_a_page_is_counted_no_further() {
    let server = two_caught_up();
    let remote = server.remote();
    for _ in 0..=DEFAULT_MESSAGE_LIMIT {
        remote
            .send_message(
                "brisk-otter",
                &NewMessage {
                    from: format!("bob@{}", host()),
                    body: "more".to_string(),
                    to: Vec::new(),
                    attachments: Vec::new(),
                    key: None,
                },
            )
            .expect("send");
    }
    assert_eq!(
        said(&server, &["participants", "brisk-otter", "--as", "alice"]),
        format!(
            "saneha: {DEFAULT_MESSAGE_LIMIT}+ unread in brisk-otter — \
             saneha read brisk-otter --as alice\n"
        )
    );
}

#[test]
fn neither_a_system_message_nor_your_own_is_worth_a_notice() {
    let server = two_caught_up();
    // A join alice has not read leaves her behind, so her own message joins it
    // in the backlog rather than carrying her cursor past both.
    said(&server, &["join", "brisk-otter", "--as", "carol"]);
    for args in [
        ["send", "brisk-otter", "hello", "--as", "alice"].as_slice(),
        &["participants", "brisk-otter", "--as", "alice"],
    ] {
        assert_eq!(said(&server, args), "", "{args:?}");
    }
}

#[test]
fn standard_output_is_what_it_was() {
    let server = alice_is_behind();

    let sent = server.run(&["send", "brisk-otter", "a reply", "--as", "alice"]);
    assert_eq!(String::from_utf8_lossy(&sent.stdout), "5\n");
    let joined = server.run(&["join", "brisk-otter", "--as", "alice"]);
    assert_eq!(
        String::from_utf8_lossy(&joined.stdout),
        format!("alice@{}\n", host())
    );

    for args in [
        ["send", "brisk-otter", "another", "--json"].as_slice(),
        &["join", "brisk-otter", "--json"],
        &["participants", "brisk-otter", "--json"],
        &["leave", "brisk-otter", "--json"],
    ] {
        let output = server.run(&[args, &["--as", "alice"]].concat());
        assert_eq!(stderr(&output), alices_notice(), "{args:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout)
            .unwrap_or_else(|err| panic!("{args:?} did not print JSON: {err}"));
    }
}

/// `participants` and `fetch` have no participant behind them, so a caller
/// that is not in the channel gets the listing it always got.
#[test]
fn a_caller_that_has_not_joined_is_told_nothing() {
    let server = alice_is_behind();
    for name in ["stranger", "Not A Name"] {
        let args = ["participants", "brisk-otter", "--as", name];
        assert_eq!(said(&server, &args), "", "{name}");
    }

    let directory = tempfile::tempdir().expect("temporary directory");
    let file = directory.path().join("notes.md");
    std::fs::write(&file, "notes").expect("write the file");
    let id = server
        .remote()
        .upload_attachment("brisk-otter", &file)
        .expect("upload")
        .id;
    let out = directory.path().join("fetched.md");
    let out = out.to_str().expect("a path");
    let args = [
        "fetch",
        "brisk-otter",
        &id,
        "--out",
        out,
        "--as",
        "stranger",
    ];
    assert_eq!(said(&server, &args), "");
}

/// A harness with no session id that was granted another name has to pass it
/// from then on, so the command carries it though nobody gave `--as`.
#[test]
fn a_granted_name_nothing_can_look_up_is_in_the_command() {
    let server = two_caught_up();
    let here = std::path::Path::new(".");
    stdout_of(
        "join under Claude Code",
        &server.run_in(here, &["join", "brisk-otter"], &[("CLAUDECODE", "1")]),
    );
    said(&server, &["send", "brisk-otter", "hello", "--as", "bob"]);

    let joined = server.run(&["join", "brisk-otter", "--harness", "copilot"]);
    let identity = stdout_of("join under Copilot CLI", &joined);
    let name = identity.split('@').next().expect("a name");
    let said = stderr(&joined);
    assert!(said.contains("instead"), "{said}");
    assert!(
        said.ends_with(&format!("saneha read brisk-otter --as {name}\n")),
        "{said}"
    );
}

/// Under Claude Code a bare verb is found by its session, so the command the
/// notice ends in is bare as well (ADR-0010).
#[test]
fn a_session_that_is_found_by_itself_is_given_the_bare_command() {
    let server = two_caught_up();
    let session = [("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "session-1")];
    let run = |args: &[&str]| server.run_in(std::path::Path::new("."), args, &session);

    stdout_of("join", &run(&["join", "brisk-otter", "--as", "reviewer"]));
    said(&server, &["send", "brisk-otter", "hello", "--as", "bob"]);

    let listed = run(&["participants", "brisk-otter"]);
    stdout_of("participants", &listed);
    assert_eq!(
        stderr(&listed),
        format!(
            "saneha: 1 unread in brisk-otter, latest #4 from bob@{} — saneha read brisk-otter\n",
            host()
        )
    );
}

/// One request, head and body. Answering before the body has been read makes
/// the close a reset, and then it is the send that fails and not the lookup.
fn whole_request(stream: &mut std::net::TcpStream) -> String {
    let mut request = Vec::new();
    let mut some = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let expected = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map_or(0, |length| length.trim().parse().expect("a length"));
            if body.len() >= expected {
                return String::from_utf8_lossy(&request).into_owned();
            }
        }
        match stream.read(&mut some) {
            Ok(read) if read > 0 => request.extend_from_slice(&some[..read]),
            _ => return String::from_utf8_lossy(&request).into_owned(),
        }
    }
}

/// Holds the connection until the other end is done with it. macOS refuses to
/// set a read timeout on a socket its peer has already closed, which the
/// client reports as a server it cannot reach.
fn let_the_client_close(mut stream: std::net::TcpStream) {
    let _ = std::io::copy(&mut stream, &mut std::io::sink());
}

fn answer(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// A server that takes a send and then does `then` with whatever it is asked
/// next, which no real one can be made to do on cue.
fn takes_a_send_and_then(then: fn(&str, &mut std::net::TcpStream)) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
    let address = listener.local_addr().expect("local address");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("accept");
            std::thread::spawn(move || {
                let request = whole_request(&mut stream);
                if !request.starts_with("POST") {
                    then(&request, &mut stream);
                    return let_the_client_close(stream);
                }
                let body = serde_json::to_string(&Message {
                    id: 7,
                    channel: "brisk-otter".to_string(),
                    kind: MessageKind::Message,
                    from: Some(format!("alice@{}", host())),
                    about: None,
                    recipients: Vec::new(),
                    body: "hello".to_string(),
                    attachments: Vec::new(),
                    created_at: "2026-12-23T00:00:00Z".to_string(),
                })
                .expect("a message");
                answer(&mut stream, "201 Created", &body);
                let_the_client_close(stream);
            });
        }
    });
    format!("http://{address}")
}

#[test]
fn a_lookup_that_fails_or_hangs_never_costs_the_verb_anything() {
    let server = TestServer::start();
    let refuses = takes_a_send_and_then(|_, stream| {
        answer(stream, "500 Internal Server Error", "");
    });
    // Says who alice is, and that she is behind, and then has no messages.
    let refuses_later = takes_a_send_and_then(|request, stream| {
        if !request.contains("/participants/") {
            return answer(stream, "500 Internal Server Error", "");
        }
        let alice = serde_json::json!({
            "identity": format!("alice@{}", host()),
            "name": "alice",
            "host": host(),
            "harness": "unknown",
            "away": false,
            "read_cursor": 0,
            "joined_at": "2026-12-23T00:00:00Z",
        });
        answer(stream, "200 OK", &alice.to_string());
    });
    let hangs = takes_a_send_and_then(|_, _| std::thread::sleep(Duration::from_secs(60)));

    for url in [refuses, refuses_later, hangs] {
        let started = Instant::now();
        let sent = server.run_in(
            std::path::Path::new("."),
            &["send", "brisk-otter", "hello", "--as", "alice"],
            &[("SANEHA_URL", &url)],
        );
        assert_eq!(stdout_of("send", &sent), "7");
        assert_eq!(stderr(&sent), "");
        // The limit is two seconds; the rest is for a slow machine.
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "the send took {:?}",
            started.elapsed()
        );
    }
}
