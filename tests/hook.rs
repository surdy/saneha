//! What Claude Code's hooks run: who is told, of what, how often, and the exit
//! code and the stream it is said on (ADR-0013).
//!
//! Every test runs the real `saneha hook` as its own process with a hook's
//! JSON on its standard input, because the streams and the exit code are the
//! whole of what a harness sees.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use saneha::api::{JoinRequest, NewMessage};
use saneha::client::{JoinAnswer, Remote};

mod support;

use support::TestServer;

/// How long a hook that should have ended is given to do it.
const PATIENCE: Duration = Duration::from_secs(5);

/// Long enough for a wake to have happened if one was going to.
const SETTLE: Duration = Duration::from_millis(600);

const SESSION: &str = "00893aaf-19fa-41d2-8238-13269b9b3ca0";

fn join(remote: &Remote, channel: &str, name: &str, session: Option<&str>) -> String {
    let request = JoinRequest {
        name: name.to_string(),
        host: "here".to_string(),
        harness: "claude".to_string(),
        key: None,
        session_id: session.map(str::to_string),
        pid: None,
        pid_started_at: None,
        cwd: None,
        madari_pane: None,
        same_host_session_live: false,
        held_session_id: None,
    };
    match remote.join(channel, &request).expect("join") {
        JoinAnswer::Granted(joined) => joined.identity,
        JoinAnswer::Stale(message) => panic!("{message}"),
    }
}

fn send(remote: &Remote, channel: &str, from: &str, body: &str) -> i64 {
    let message = NewMessage {
        from: from.to_string(),
        body: body.to_string(),
        to: Vec::new(),
        attachments: Vec::new(),
        key: None,
    };
    remote.send_message(channel, &message).expect("send").id
}

/// A server with `eager-delta` in it, `beta` there as [`SESSION`], and `lead`
/// there as somebody else.
fn conversation() -> (TestServer, Remote) {
    let server = TestServer::start();
    let remote = server.remote();
    remote
        .create_channel(Some("eager-delta"), None)
        .expect("create");
    join(&remote, "eager-delta", "lead", None);
    join(&remote, "eager-delta", "beta", Some(SESSION));
    (server, remote)
}

/// The JSON Claude Code's documentation shows for each event.
fn input(event: &str, session: &str) -> serde_json::Value {
    serde_json::json!({
        "session_id": session,
        "transcript_path": "/tmp/transcript.jsonl",
        "cwd": "/tmp",
        "permission_mode": "default",
        "hook_event_name": event,
        "tool_name": "Bash",
        "tool_input": {"command": "true"},
        "tool_response": {"stdout": "", "stderr": ""},
    })
}

struct Hook {
    child: Child,
}

struct Ended {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Ended {
    #[track_caller]
    fn silent(&self) {
        assert_eq!(
            (self.code, self.out.as_str(), self.err.as_str()),
            (Some(0), "", "")
        );
    }
}

impl Hook {
    fn start(mut command: Command, input: &str) -> Hook {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the hook");
        child
            .stdin
            .take()
            .expect("standard input")
            .write_all(input.as_bytes())
            .expect("write the hook's input");
        Hook { child }
    }

    fn running(&mut self) -> bool {
        self.child.try_wait().expect("ask").is_none()
    }

    fn finish(mut self) -> Ended {
        let deadline = Instant::now() + PATIENCE;
        while self.running() {
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                panic!("the hook was still running after {PATIENCE:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (mut out, mut err) = (String::new(), String::new());
        let mut stdout = self.child.stdout.take().expect("stdout");
        stdout.read_to_string(&mut out).expect("read stdout");
        let mut stderr = self.child.stderr.take().expect("stderr");
        stderr.read_to_string(&mut err).expect("read stderr");
        let code = self.child.wait().expect("reap").code();
        Ended { code, out, err }
    }
}

fn check(server: &TestServer) -> Ended {
    let input = input("PostToolUse", SESSION).to_string();
    Hook::start(server.command(&["hook", "check"]), &input).finish()
}

fn wait(server: &TestServer, args: &[&str]) -> Hook {
    let args = [&["hook", "wait"], args].concat();
    Hook::start(server.command(&args), &input("Stop", SESSION).to_string())
}

fn context(ended: &Ended) -> String {
    assert_eq!((ended.code, ended.err.as_str()), (Some(0), ""));
    let answer: serde_json::Value = serde_json::from_str(&ended.out).expect("one JSON object");
    let specific = &answer["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "PostToolUse");
    specific["additionalContext"]
        .as_str()
        .expect("additionalContext")
        .to_string()
}

fn state(server: &TestServer) -> std::path::PathBuf {
    server.home().join(".local/state/saneha/hooks")
}

#[test]
fn the_lookup_covers_every_open_channel_the_session_is_present_in() {
    let (server, remote) = conversation();
    for name in ["calm-heron", "left-behind", "shut-door", "not-mine"] {
        remote.create_channel(Some(name), None).expect("create");
        join(&remote, name, "lead", None);
        if name != "not-mine" {
            join(&remote, name, "worker", Some(SESSION));
        }
        send(&remote, name, "lead@here", "hello");
    }
    remote.leave("left-behind", "worker@here").expect("leave");
    remote
        .close_channel("shut-door", "lead@here")
        .expect("close");
    send(&remote, "eager-delta", "beta@here", "my own words");

    let (status, body) = server.raw("GET", &format!("/sessions/{SESSION}/unread"), b"");
    assert_eq!(status, 200);
    let body: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        body,
        serde_json::json!({"channels": [
            {"channel": "calm-heron", "identity": "worker@here", "unread": 1, "newest": 3,
             "from": "lead@here", "newest_for_it": 3},
            {"channel": "eager-delta", "identity": "beta@here", "unread": 0},
        ]})
    );

    let (status, body) = server.raw("GET", "/sessions/nobody/unread?hold=60", b"");
    assert_eq!((status, body.as_str()), (200, "{\"channels\":[]}"));
    let (status, _) = server.raw("GET", "/sessions/nobody/unread?known=nonsense", b"");
    assert_eq!(status, 400);
}

#[test]
fn check_points_at_what_is_unread_and_moves_nothing() {
    let (server, remote) = conversation();
    check(&server).silent();

    send(&remote, "eager-delta", "lead@here", "the secret plan");
    let latest = send(&remote, "eager-delta", "lead@here", "and the rest");
    let said = context(&check(&server));
    assert!(
        said.starts_with(&format!(
            "saneha: 2 unread in eager-delta, latest #{latest} from lead@here — saneha read \
             eager-delta --as beta\n"
        )),
        "{said}"
    );
    assert!(said.contains("did not type it"), "{said}");
    assert!(!said.contains("the secret plan"), "{said}");
    let beta = remote
        .participant("eager-delta", "beta@here")
        .expect("look up")
        .expect("beta");
    assert_eq!(beta.read_cursor, 0);
}

#[test]
fn check_says_a_thing_once_and_the_next_thing_again() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    context(&check(&server));
    check(&server).silent();
    // The turn ends with it still unread, by choice. That is not a wake.
    let mut waiting = wait(&server, &[]);
    server.wait_until_holding(1);
    std::thread::sleep(SETTLE);
    assert!(waiting.running());

    send(&remote, "eager-delta", "lead@here", "two");
    assert_eq!(waiting.finish().code, Some(2));
    assert!(context(&check(&server)).contains("2 unread"));
    check(&server).silent();
}

#[test]
fn parallel_checks_say_it_once_between_them() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let input = input("PostToolUse", SESSION).to_string();
    let hooks: Vec<Hook> = (0..6)
        .map(|_| Hook::start(server.command(&["hook", "check"]), &input))
        .collect();
    let spoke = hooks
        .into_iter()
        .map(Hook::finish)
        .filter(|ended| !ended.out.is_empty())
        .count();
    assert_eq!(spoke, 1);
}

#[test]
fn a_subagent_is_told_nothing_and_does_not_spend_the_notice() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let mut inside = input("PostToolUse", SESSION);
    inside["agent_id"] = "agent-1".into();
    Hook::start(server.command(&["hook", "check"]), &inside.to_string())
        .finish()
        .silent();
    context(&check(&server));
}

#[test]
fn the_session_comes_from_the_environment_when_the_input_has_none() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let mut command = server.command(&["hook", "check"]);
    command.env("CLAUDE_CODE_SESSION_ID", SESSION);
    context(&Hook::start(command, "").finish());
}

#[test]
fn wait_exits_two_on_what_is_already_there_and_says_it_on_stderr() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let ended = wait(&server, &[]).finish();
    assert_eq!((ended.code, ended.out.as_str()), (Some(2), ""));
    assert!(ended.err.starts_with("saneha: 1 unread in eager-delta"));

    // Still unread at the next turn's end, and not worth another turn.
    let ended = wait(&server, &["--timeout", "1"]).finish();
    ended.silent();
}

#[test]
fn wait_is_woken_by_a_message_in_any_channel_and_by_nothing_else() {
    let (server, remote) = conversation();
    remote
        .create_channel(Some("calm-heron"), None)
        .expect("create");
    join(&remote, "calm-heron", "lead", None);
    join(&remote, "calm-heron", "beta", Some(SESSION));

    let mut waiting = wait(&server, &[]);
    server.wait_until_holding(1);
    assert_eq!(server.held_waits(), 1, "one request, not one per channel");

    join(&remote, "calm-heron", "gamma", None);
    remote.leave("calm-heron", "gamma@here").expect("leave");
    send(&remote, "eager-delta", "beta@here", "my own words");
    std::thread::sleep(SETTLE);
    assert!(waiting.running(), "none of those is a message from anybody");

    send(&remote, "calm-heron", "lead@here", "hello");
    let ended = waiting.finish();
    assert_eq!(ended.code, Some(2));
    assert!(ended.err.contains("in calm-heron"), "{}", ended.err);
    assert_eq!(server.held_waits(), 0);
}

#[test]
fn wait_is_not_woken_by_what_is_for_somebody_else_and_check_still_says_it() {
    let (server, remote) = conversation();
    join(&remote, "eager-delta", "gamma", None);
    // Before the wait and during it, since the two are looked at differently.
    send(&remote, "eager-delta", "lead@here", "@gamma one");
    let mut waiting = wait(&server, &[]);
    server.wait_until_holding(1);
    send(&remote, "eager-delta", "lead@here", "@gamma two");
    std::thread::sleep(SETTLE);
    assert!(waiting.running(), "both are for gamma");
    assert!(context(&check(&server)).contains("2 unread in eager-delta"));

    send(&remote, "eager-delta", "lead@here", "@beta three");
    assert_eq!(waiting.finish().code, Some(2));
}

#[test]
fn a_message_for_the_session_wakes_it_from_behind_one_that_is_not() {
    for body in ["@beta one", "@all one", "one, to nobody in particular"] {
        let (server, remote) = conversation();
        join(&remote, "eager-delta", "gamma", None);
        send(&remote, "eager-delta", "lead@here", body);
        send(&remote, "eager-delta", "lead@here", "@gamma two");
        let ended = wait(&server, &[]).finish();
        assert_eq!(ended.code, Some(2), "{body}");
        assert!(ended.err.contains("2 unread"), "{}", ended.err);
        // It is one wake, whatever is sent to somebody else after it.
        send(&remote, "eager-delta", "lead@here", "@gamma three");
        wait(&server, &["--timeout", "1"]).finish().silent();
    }
}

#[test]
fn wait_finds_a_channel_joined_while_it_was_held() {
    let (server, remote) = conversation();
    let waiting = wait(&server, &["--hold", "1"]);
    server.wait_until_holding(1);
    remote
        .create_channel(Some("calm-heron"), None)
        .expect("create");
    join(&remote, "calm-heron", "lead", None);
    join(&remote, "calm-heron", "beta", Some(SESSION));
    send(&remote, "calm-heron", "lead@here", "hello");
    let ended = waiting.finish();
    assert_eq!(ended.code, Some(2));
    assert!(ended.err.contains("in calm-heron"), "{}", ended.err);
}

#[test]
fn an_ending_with_nothing_new_is_silent() {
    let (server, remote) = conversation();
    wait(&server, &["--timeout", "1"]).finish().silent();

    let waiting = wait(&server, &[]);
    server.wait_until_holding(1);
    remote
        .close_channel("eager-delta", "lead@here")
        .expect("close");
    waiting.finish().silent();
}

#[test]
fn a_session_has_one_waiter_and_a_killed_one_does_not_block_the_next() {
    let (server, remote) = conversation();
    let mut first = wait(&server, &[]);
    server.wait_until_holding(1);
    wait(&server, &[]).finish().silent();
    assert!(first.running());

    first.child.kill().expect("kill");
    first.child.wait().expect("reap");
    let mut second = wait(&server, &[]);
    std::thread::sleep(SETTLE);
    assert!(second.running());
    send(&remote, "eager-delta", "lead@here", "one");
    assert_eq!(second.finish().code, Some(2));
}

/// The harness goes and its waiter goes with it, or the lock would keep every
/// waiter of the resumed session out.
#[test]
fn a_waiter_does_not_outlive_the_process_that_started_it() {
    let (server, _remote) = conversation();
    // Two commands, so the shell stays as the parent rather than becoming the
    // hook. The input goes through a file: a background job's own is /dev/null.
    let input_file = server.home().join("input.json");
    std::fs::write(&input_file, input("Stop", SESSION).to_string()).expect("write the input");
    let mut harness = server
        .shell("\"$SANEHA\" hook wait < \"$HOME/input.json\"; true")
        .spawn()
        .expect("start a harness");
    server.wait_until_holding(1);
    harness.kill().expect("kill the harness");
    harness.wait().expect("reap");

    // It looks every five seconds.
    let deadline = Instant::now() + PATIENCE * 3;
    while server.held_waits() > 0 {
        assert!(Instant::now() < deadline, "the waiter outlived its harness");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut next = wait(&server, &[]);
    std::thread::sleep(SETTLE);
    assert!(next.running(), "the lock went with the old waiter");
    next.child.kill().expect("kill");
}

/// An entry written by hand can leave a shell between the harness and the
/// waiter. The harness publishes its pid, and that is what is watched.
#[cfg(unix)]
#[test]
fn a_waiter_under_a_shell_ends_with_the_harness_it_was_told_of() {
    let (server, _remote) = conversation();
    let mut harness = Command::new("sleep").arg("60").spawn().expect("a harness");
    let mut command = server.shell("\"$SANEHA\" hook wait; true");
    command.env("CLAUDE_PID", harness.id().to_string());
    let mut between = Hook::start(command, &input("Stop", SESSION).to_string());
    server.wait_until_holding(1);
    std::thread::sleep(SETTLE);
    assert!(between.running());

    harness.kill().expect("kill the harness");
    harness.wait().expect("reap");
    let deadline = Instant::now() + PATIENCE * 3;
    while server.held_waits() > 0 {
        assert!(Instant::now() < deadline, "the waiter outlived its harness");
        std::thread::sleep(Duration::from_millis(20));
    }
    between.finish().silent();
}

/// `claude -p` waits for the hook before it exits, so there it must not hold.
#[test]
fn a_print_mode_session_is_not_held_open() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let mut command = server.command(&["hook", "wait"]);
    command.env("CLAUDE_CODE_ENTRYPOINT", "sdk-cli");
    Hook::start(command, &input("Stop", SESSION).to_string())
        .finish()
        .silent();
}

#[test]
fn a_session_in_no_channel_is_silent_and_leaves_no_files() {
    let server = TestServer::start();
    check(&server).silent();
    wait(&server, &[]).finish().silent();
    assert!(!state(&server).exists());
}

#[test]
fn no_server_or_a_dead_one_or_nonsense_is_silent() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let stop = input("Stop", SESSION).to_string();
    for verb in ["check", "wait"] {
        // Nothing listens on port 1; the empty address is no address at all.
        for url in ["http://127.0.0.1:1", "", "http://"] {
            let mut command = server.command(&["hook", verb]);
            command.env("SANEHA_URL", url).env_remove("XDG_CONFIG_HOME");
            let started = Instant::now();
            Hook::start(command, &stop).finish().silent();
            assert!(started.elapsed() < Duration::from_secs(4));
        }
        for nonsense in ["", "not json", "{\"session_id\": \"../../etc\"}"] {
            Hook::start(server.command(&["hook", verb]), nonsense)
                .finish()
                .silent();
        }
    }
    // The dead address was left alone; this one still answers.
    context(&check(&server));
}

#[test]
fn a_server_that_never_answers_costs_two_seconds_once() {
    let server = TestServer::start();
    let deaf = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", deaf.local_addr().expect("address"));
    let input = input("PostToolUse", SESSION).to_string();
    let run = || {
        let mut command = server.command(&["hook", "check"]);
        command.env("SANEHA_URL", &url);
        let started = Instant::now();
        Hook::start(command, &input).finish().silent();
        started.elapsed()
    };
    let first = run();
    assert!(first >= Duration::from_secs(1) && first < Duration::from_secs(4));
    assert!(run() < Duration::from_secs(1));
}

/// `check` as Claude Code runs it where `entry` is its entrypoint.
fn check_in(server: &TestServer, entry: &str) -> Ended {
    let mut command = server.command(&["hook", "check"]);
    command.env("CLAUDE_CODE_ENTRYPOINT", entry);
    Hook::start(command, &input("PostToolUse", SESSION).to_string()).finish()
}

#[test]
fn check_says_once_that_the_hooks_do_the_waiting_and_only_where_they_do() {
    let (server, remote) = conversation();
    for entry in ["sdk-cli", "sdk-ts", "claude-vscode"] {
        check_in(&server, entry).silent();
    }
    let said = context(&check_in(&server, "cli"));
    assert!(said.contains("Run no `saneha wait`"), "{said}");
    assert!(said.contains("did not type it"), "{said}");
    check_in(&server, "cli").silent();

    // A session in no channel is promised nothing, and is once it joins.
    let other = serde_json::json!({"session_id": "other", "hook_event_name": "PostToolUse"});
    let run = || {
        let mut command = server.command(&["hook", "check"]);
        command.env("CLAUDE_CODE_ENTRYPOINT", "cli");
        Hook::start(command, &other.to_string()).finish()
    };
    run().silent();
    join(&remote, "eager-delta", "gamma", Some("other"));
    send(&remote, "eager-delta", "lead@here", "@gamma one");
    let said = context(&run());
    assert!(said.contains("Run no `saneha wait`") && said.contains("1 unread"));
    assert_eq!(said.matches("did not type it").count(), 1, "{said}");
}

#[test]
fn wait_rides_out_a_server_that_is_away_only_for_a_session_it_promised() {
    let (server, _remote) = conversation();
    let away = || {
        let mut command = server.command(&["hook", "wait", "--timeout", "4"]);
        command.env("SANEHA_URL", "http://127.0.0.1:1");
        Hook::start(command, &input("Stop", SESSION).to_string())
    };
    let started = Instant::now();
    away().finish().silent();
    assert!(started.elapsed() < Duration::from_secs(3));

    context(&check_in(&server, "cli"));
    let mut waiting = away();
    std::thread::sleep(SETTLE);
    assert!(waiting.running(), "it is the only wait this session has");
    // And it is the one waiter, so a second turn's end adds no other.
    away().finish().silent();
    assert!(waiting.running());
    waiting.finish().silent();

    // Nor does an answer that is not this server's end it.
    let mut command = server.command(&["hook", "wait", "--timeout", "3"]);
    command.env("SANEHA_URL", format!("{}/elsewhere", server.url));
    let mut waiting = Hook::start(command, &input("Stop", SESSION).to_string());
    std::thread::sleep(SETTLE);
    assert!(waiting.running(), "a 404 is ridden out too");
    waiting.finish().silent();
}

#[test]
fn plain_init_installs_claude_code_s_hooks_unless_they_were_refused() {
    let server = TestServer::start();
    let settings = server.home().join(".claude/settings.json");
    let run = |args: &[&str]| support::stdout_of("init", &server.run(args));

    // No Claude Code, no hooks, and no directory made for one.
    run(&["init"]);
    assert!(!server.home().join(".claude").exists());

    std::fs::create_dir_all(server.home().join(".claude/skills")).expect("a harness");
    run(&["init", "--dry-run"]);
    assert!(!settings.exists());
    assert!(run(&["init"]).contains("hooks installed"));
    assert!(run(&["init"]).contains("hooks up to date"));

    // A refusal outlasts the next init, and a dry run of one is not one.
    run(&["init", "--no-hooks", "--dry-run"]);
    assert!(run(&["init"]).contains("hooks up to date"));
    run(&["init", "--no-hooks"]);
    let after = server.run(&["init"]);
    assert!(!support::stdout_of("init", &after).contains("hooks"));
    assert!(String::from_utf8_lossy(&after.stderr).contains("--hooks puts them back"));
    assert_eq!(std::fs::read_to_string(&settings).expect("read"), "{}\n");
    assert!(run(&["init", "--hooks"]).contains("hooks updated"));
    assert!(run(&["init"]).contains("hooks up to date"));

    // Settings it cannot read are left alone, and the rest is still reported.
    std::fs::write(&settings, "{ mine").expect("break it");
    let refused = server.run(&["init"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stdout).contains("SKILL.md"));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("not valid JSON"));
    assert_eq!(std::fs::read_to_string(&settings).expect("read"), "{ mine");
}

#[test]
fn init_installs_the_hooks_once_and_takes_them_out() {
    let server = TestServer::start();
    std::fs::create_dir_all(server.home().join(".claude/skills")).expect("a harness");
    let settings = server.home().join(".claude/settings.json");

    support::stdout_of("dry run", &server.run(&["init", "--hooks", "--dry-run"]));
    assert!(!settings.exists());

    let said = support::stdout_of("init --hooks", &server.run(&["init", "--hooks"]));
    assert!(said.contains("hooks installed"), "{said}");
    let written = std::fs::read_to_string(&settings).expect("the settings");
    let parsed: serde_json::Value = serde_json::from_str(&written).expect("JSON");
    let stop = parsed["hooks"]["Stop"][0]["hooks"][0]["command"].as_str();
    assert!(stop.is_some_and(|line| line.contains(env!("CARGO_BIN_EXE_saneha"))));

    let said = support::stdout_of("again", &server.run(&["init", "--hooks"]));
    assert!(said.contains("hooks up to date"), "{said}");
    assert_eq!(
        std::fs::read_to_string(&settings).expect("the settings"),
        written
    );

    let said = support::stdout_of("remove", &server.run(&["init", "--no-hooks"]));
    assert!(said.contains("hooks removed"), "{said}");
    assert_eq!(std::fs::read_to_string(&settings).expect("read"), "{}\n");
    let said = support::stdout_of("remove again", &server.run(&["init", "--no-hooks"]));
    assert!(said.contains("hooks not installed"), "{said}");

    std::fs::write(&settings, "{ mine").expect("break it");
    let refused = server.run(&["init", "--hooks"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("not valid JSON"));
    assert_eq!(
        std::fs::read_to_string(&settings).expect("the settings"),
        "{ mine"
    );
}

/// The command `init --hooks` writes for `event`, ready to run, with the
/// binary it names replaced by `binary`.
fn installed(server: &TestServer, event: &str, binary: &str) -> Command {
    std::fs::create_dir_all(server.home().join(".claude")).expect("a harness");
    let init = server.run(&["init", "--hooks"]);
    support::stdout_of("init --hooks", &init);
    // The binary under test is a Cargo build, and that is worth a word.
    assert!(String::from_utf8_lossy(&init.stderr).contains("Cargo build"));
    let settings = std::fs::read(server.home().join(".claude/settings.json")).expect("settings");
    let settings: serde_json::Value = serde_json::from_slice(&settings).expect("JSON");
    let handler = &settings["hooks"][event][0]["hooks"][0];
    assert!(
        handler.get("args").is_none(),
        "an old Claude Code ignores it"
    );
    let line = handler["command"].as_str().expect("command");
    let named = format!("'{}'", env!("CARGO_BIN_EXE_saneha"));
    assert!(line.ends_with(&named), "{line}");

    // `server.command` for its environment, and none of its program.
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(line.replace(&named, &format!("'{binary}'")));
    for (key, value) in server.command(&[]).get_envs() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    command
}

/// What an older binary does with a verb it does not have is exit 2, which is
/// the code that wakes. The installed entry has to stand in front of that.
#[cfg(unix)]
#[test]
fn an_installed_hook_is_silent_over_a_binary_without_the_verb() {
    use std::os::unix::fs::PermissionsExt;

    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let old = server.home().join("saneha");
    std::fs::write(
        &old,
        "#!/bin/sh\necho 'unrecognized subcommand' >&2\nexit 2\n",
    )
    .expect("write");
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let old = old.to_str().expect("a path");
    assert_eq!(
        Command::new(old).output().expect("run").status.code(),
        Some(2)
    );

    for event in ["PostToolUse", "PostToolUseFailure", "Stop"] {
        for binary in [old, "/nowhere/saneha"] {
            let input = input(event, SESSION).to_string();
            Hook::start(installed(&server, event, binary), &input)
                .finish()
                .silent();
        }
    }
}

#[test]
fn an_installed_hook_says_what_the_verb_says() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    let binary = env!("CARGO_BIN_EXE_saneha");
    let failed = input("PostToolUseFailure", SESSION).to_string();
    let ended = Hook::start(installed(&server, "PostToolUseFailure", binary), &failed).finish();
    let answer: serde_json::Value = serde_json::from_str(&ended.out).expect("one JSON object");
    let specific = &answer["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "PostToolUseFailure");
    assert!(specific["additionalContext"].is_string());

    send(&remote, "eager-delta", "lead@here", "two");
    let stop = input("Stop", SESSION).to_string();
    let ended = Hook::start(installed(&server, "Stop", binary), &stop).finish();
    assert_eq!((ended.code, ended.out.as_str()), (Some(2), ""));
    assert!(ended.err.starts_with("saneha: 2 unread"), "{}", ended.err);
}

/// The guard ends in `exec`, so the process the harness started is the waiter
/// itself and not a shell in between that would outlive the harness for it.
#[test]
fn an_installed_waiter_is_the_harness_s_own_child() {
    let (server, _remote) = conversation();
    let stop = input("Stop", SESSION).to_string();
    let command = installed(&server, "Stop", env!("CARGO_BIN_EXE_saneha"));
    let mut waiting = Hook::start(command, &stop);
    server.wait_until_holding(1);
    let holder = std::fs::read_to_string(state(&server).join(format!("{SESSION}.wait")))
        .expect("the lock names its holder");
    assert_eq!(holder.trim(), waiting.child.id().to_string());
    waiting.child.kill().expect("kill");
    waiting.child.wait().expect("reap");
}

#[test]
fn a_usage_error_under_hook_is_not_the_code_that_wakes() {
    let server = TestServer::start();
    for args in [
        &["hook", "wait", "--bogus"][..],
        &["hook", "nope"],
        &["hook", "wait", "--timeout", "0"],
        &["hook"],
        &["--as", "x", "hook", "nope"],
        &["--as=x", "--harness", "y", "hook", "wait", "--bogus"],
        &["--bogus", "hook", "check"],
        &["--as", "--harness", "y", "hook", "check"],
    ] {
        assert_eq!(server.run(args).status.code(), Some(1), "{args:?}");
    }
    // Another verb's usage error is what it was, whoever it is run as.
    for args in [
        &["--as", "hook", "send"][..],
        &["--as=x", "nope"],
        &["send", "hook", "--bogus"],
    ] {
        assert_eq!(server.run(args).status.code(), Some(2), "{args:?}");
    }
    assert_eq!(
        server.run(&["hook", "wait", "--help"]).status.code(),
        Some(0)
    );
    assert_eq!(server.run(&["wait", "--bogus"]).status.code(), Some(2));
}

/// A verb run by the session itself, as Claude Code's shell would run it.
fn verb(server: &TestServer, args: &[&str]) -> std::process::Output {
    let env = [("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", SESSION)];
    server.run_in(std::path::Path::new("."), args, &env)
}

/// `eager-delta` with `beta` joined by the CLI, on this host, so that a verb
/// finds it by its session. The state directory is there when `hooks` is, as
/// it is on any machine where a hook has had something to say.
fn joined_by_the_cli(hooks: bool) -> (TestServer, Remote) {
    let server = TestServer::start();
    let remote = server.remote();
    remote
        .create_channel(Some("eager-delta"), None)
        .expect("create");
    join(&remote, "eager-delta", "lead", None);
    let joined = verb(&server, &["join", "eager-delta", "--as", "beta"]);
    support::stdout_of("join", &joined);
    if hooks {
        std::fs::create_dir_all(state(&server)).expect("the state directory");
    }
    (server, remote)
}

fn said(output: &std::process::Output) -> String {
    support::stdout_of("the verb", output);
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn what_a_verb_has_just_said_the_hooks_do_not_say_again() {
    let (server, remote) = joined_by_the_cli(true);
    send(&remote, "eager-delta", "lead@here", "one");
    let line = said(&verb(&server, &["send", "eager-delta", "busy"]));
    assert!(
        line.starts_with("saneha: 1 unread in eager-delta"),
        "{line}"
    );
    check(&server).silent();
    let mut waiting = wait(&server, &[]);
    server.wait_until_holding(1);
    std::thread::sleep(SETTLE);
    assert!(waiting.running(), "it was told, so that is not a wake");

    // The verb goes on saying it, and a newer message is news to the hooks.
    assert_eq!(said(&verb(&server, &["participants", "eager-delta"])), line);
    send(&remote, "eager-delta", "lead@here", "two");
    assert_eq!(waiting.finish().code, Some(2));
    let notice = context(&check(&server));

    // One set of words, and a hook's notice does not quiet a verb.
    let args = ["participants", "eager-delta", "--as", "beta"];
    let line = said(&verb(&server, &args));
    assert_eq!(notice.lines().next(), Some(line.trim_end()));
}

#[test]
fn a_verb_that_did_not_tell_this_session_leaves_the_hooks_to_do_it() {
    let (server, remote) = joined_by_the_cli(true);
    let other = server.run(&["join", "eager-delta", "--as", "other"]);
    support::stdout_of("join", &other);
    send(&remote, "eager-delta", "lead@here", "one");

    // Told about somebody else's unread messages, not its own.
    let args = ["participants", "eager-delta", "--as", "other"];
    assert!(said(&verb(&server, &args)).contains("1 unread"));
    // Told into /dev/null.
    let mut discarded = server.shell("\"$SANEHA\" participants eager-delta 2>/dev/null");
    discarded
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", SESSION);
    support::stdout_of("participants", &discarded.output().expect("run"));
    context(&check(&server));
}

/// There is no newest message to record, and the hook knows what the verb's
/// line could not say.
#[test]
fn a_backlog_the_verb_could_not_count_is_said_by_the_hook_too() {
    let (server, remote) = joined_by_the_cli(true);
    for _ in 0..=saneha::api::DEFAULT_MESSAGE_LIMIT {
        send(&remote, "eager-delta", "lead@here", "more");
    }
    let line = said(&verb(&server, &["participants", "eager-delta"]));
    assert!(line.contains("500+ unread"), "{line}");
    assert!(context(&check(&server)).contains("501 unread in eager-delta, latest #"));
}

#[test]
fn a_verb_makes_no_state_directory_and_does_not_mind_a_broken_one() {
    let (server, remote) = joined_by_the_cli(false);
    send(&remote, "eager-delta", "lead@here", "one");
    let line = said(&verb(&server, &["participants", "eager-delta"]));
    assert!(line.contains("1 unread"), "{line}");
    assert!(!server.home().join(".local").exists());

    // A directory where the record should be: nothing can be written there.
    let record = state(&server).join(format!("{SESSION}.json"));
    std::fs::create_dir_all(&record).expect("in the way");
    let again = verb(&server, &["participants", "eager-delta"]);
    assert_eq!(said(&again), line);
    assert_eq!(again.status.code(), Some(0));

    // A record somebody else has locked costs the budget and nothing more.
    std::fs::remove_dir(&record).expect("out of the way");
    let held = std::fs::File::create(&record).expect("the record");
    held.lock().expect("lock");
    let started = Instant::now();
    assert_eq!(said(&verb(&server, &["participants", "eager-delta"])), line);
    assert!(started.elapsed() < Duration::from_secs(6));
}

/// Moves everything the session has been told `seconds` into the past.
fn backdate(server: &TestServer, seconds: u64) {
    let path = state(server).join(format!("{SESSION}.json"));
    let raw = std::fs::read(&path).expect("the record");
    let mut record: serde_json::Value = serde_json::from_slice(&raw).expect("JSON");
    for told in record.as_object_mut().expect("channels").values_mut() {
        for mark in told.as_object_mut().expect("marks").values_mut() {
            let at = mark["at"].as_u64().expect("a time");
            mark["at"] = (at - seconds).into();
        }
    }
    std::fs::write(&path, record.to_string()).expect("write the record");
}

/// A subagent's shell has its parent's session id, so a verb it keeps running
/// looks like the session being told, and the session has seen none of it.
#[test]
fn a_verb_run_over_and_over_does_not_hold_the_hooks_off() {
    let (server, remote) = joined_by_the_cli(true);
    send(&remote, "eager-delta", "lead@here", "one");
    let post = || said(&verb(&server, &["send", "eager-delta", "progress"]));
    assert!(post().contains("1 unread"));
    check(&server).silent();
    backdate(&server, 30);
    assert!(post().contains("1 unread"));
    check(&server).silent();
    backdate(&server, 31);
    assert!(post().contains("1 unread"));
    context(&check(&server));

    // That was a hook's own notice, and it lasts the ten minutes.
    backdate(&server, 590);
    post();
    check(&server).silent();
    backdate(&server, 11);
    post();
    context(&check(&server));
}

#[test]
fn a_waiter_wakes_a_minute_after_a_verb_and_not_ten() {
    let (server, remote) = joined_by_the_cli(true);
    send(&remote, "eager-delta", "lead@here", "one");
    said(&verb(&server, &["participants", "eager-delta"]));
    wait(&server, &["--timeout", "1"]).finish().silent();
    backdate(&server, 61);
    said(&verb(&server, &["participants", "eager-delta"]));
    assert_eq!(wait(&server, &[]).finish().code, Some(2));
}

#[test]
fn a_locked_record_costs_check_a_second_and_a_waiter_nothing() {
    let (server, remote) = conversation();
    send(&remote, "eager-delta", "lead@here", "one");
    std::fs::create_dir_all(state(&server)).expect("the state directory");
    let record = state(&server).join(format!("{SESSION}.json"));
    let held = std::fs::File::create(&record).expect("the record");
    held.lock().expect("lock");

    let started = Instant::now();
    check(&server).silent();
    assert!(started.elapsed() < Duration::from_secs(4));
    // A waiter gives up when its own time does, and not before.
    wait(&server, &["--timeout", "1"]).finish().silent();
    let mut waiting = wait(&server, &[]);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(waiting.running());
    drop(held);
    assert_eq!(waiting.finish().code, Some(2));
}
