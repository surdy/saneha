//! Overdue: an addressed message somebody has not read for longer than the
//! server's threshold, and the three places that say so (ADR-0014).
//!
//! Nothing here waits for half an hour. A transcript is made old the way
//! `quiet.rs` makes one, by writing its timestamps, and a crossing that has to
//! happen while something is held is put a second or two away.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use saneha::api::{JoinRequest, NewMessage};
use saneha::client::{JoinAnswer, Remote};

mod support;

use support::{stdout_of, TestServer};

const SESSION: &str = "5a1b6a3e-0d0c-4a55-9b1f-1f2f3a4b5c6d";

/// The default threshold, in seconds.
const THRESHOLD: i64 = 30 * 60;

/// How long a hook that should have ended is given to do it.
const PATIENCE: Duration = Duration::from_secs(10);

fn join(remote: &Remote, name: &str, session: Option<&str>) {
    join_in(remote, name, "here", "claude", session);
}

fn join_in(remote: &Remote, name: &str, host: &str, harness: &str, session: Option<&str>) {
    let request = JoinRequest {
        name: name.to_string(),
        host: host.to_string(),
        harness: harness.to_string(),
        key: None,
        session_id: session.map(str::to_string),
        pid: None,
        pid_started_at: None,
        cwd: None,
        madari_pane: None,
        same_host_session_live: false,
        held_session_id: None,
    };
    match remote.join("eager-delta", &request).expect("join") {
        JoinAnswer::Granted(_) => {}
        JoinAnswer::Stale(message) => panic!("{message}"),
    }
}

/// `eager-delta` with `lead` in it as [`SESSION`], and two recipients.
fn conversation() -> (TestServer, Remote) {
    let server = TestServer::start();
    let remote = server.remote();
    remote
        .create_channel(Some("eager-delta"), None)
        .expect("create");
    join(&remote, "lead", Some(SESSION));
    join(&remote, "receiver", None);
    join(&remote, "other", None);
    (server, remote)
}

fn send(remote: &Remote, from: &str, body: &str) -> i64 {
    let message = NewMessage {
        from: format!("{from}@here"),
        body: body.to_string(),
        to: Vec::new(),
        attachments: Vec::new(),
        key: None,
    };
    remote
        .send_message("eager-delta", &message)
        .expect("send")
        .id
}

fn read_to(remote: &Remote, name: &str, id: i64) {
    remote
        .set_read_cursor("eager-delta", &format!("{name}@here"), id)
        .expect("read");
}

/// Makes every message up to and including `id` look `seconds` old.
fn age(server: &TestServer, id: i64, seconds: i64) {
    server
        .database()
        .execute(
            "UPDATE messages SET created_at = MIN(created_at,
                    strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?2))
              WHERE id <= ?1",
            rusqlite::params![id, format!("-{seconds} seconds")],
        )
        .expect("backdate the transcript");
}

/// Who has what overdue, as the participants route says it: the recipient,
/// whether it is away, how many, and the newest.
fn overdue(remote: &Remote) -> Vec<(String, bool, usize, i64)> {
    remote
        .participant_list("eager-delta")
        .expect("the participants")
        .overdue
        .into_iter()
        .map(|one| (one.recipient, one.away, one.count, one.newest))
        .collect()
}

fn receiver(away: bool, count: usize, newest: i64) -> (String, bool, usize, i64) {
    ("receiver@here".to_string(), away, count, newest)
}

struct Hook(Child);

impl Hook {
    fn start(server: &TestServer, verb: &str, event: &str) -> Hook {
        Hook::spawn(&mut server.command(&["hook", verb]), event)
    }

    fn spawn(command: &mut Command, event: &str) -> Hook {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the hook");
        let input = serde_json::json!({"session_id": SESSION, "hook_event_name": event});
        child
            .stdin
            .take()
            .expect("standard input")
            .write_all(input.to_string().as_bytes())
            .expect("write the hook's input");
        Hook(child)
    }

    fn running(&mut self) -> bool {
        self.0.try_wait().expect("ask").is_none()
    }

    /// The exit code, and standard output and error together.
    fn finish(mut self) -> (Option<i32>, String) {
        let deadline = Instant::now() + PATIENCE;
        while self.running() {
            if Instant::now() >= deadline {
                self.stop();
                panic!("the hook was still running after {PATIENCE:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut said = String::new();
        let mut out = self.0.stdout.take().expect("stdout");
        out.read_to_string(&mut said).expect("read stdout");
        let mut err = self.0.stderr.take().expect("stderr");
        err.read_to_string(&mut said).expect("read stderr");
        (self.0.wait().expect("reap").code(), said)
    }

    fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait(server: &TestServer) -> Hook {
    Hook::start(server, "wait", "Stop")
}

fn check(server: &TestServer) -> String {
    let (code, said) = Hook::start(server, "check", "PostToolUse").finish();
    assert_eq!(code, Some(0), "{said}");
    said
}

#[test]
fn a_message_is_overdue_from_the_threshold_until_it_is_read() {
    let (server, remote) = conversation();
    let id = send(&remote, "lead", "@receiver are you there");
    assert_eq!(overdue(&remote), []);
    age(&server, id, THRESHOLD - 60);
    assert_eq!(overdue(&remote), []);
    age(&server, id, THRESHOLD);
    assert_eq!(overdue(&remote), [receiver(false, 1, id)]);

    // A second one that is not old enough is not counted with it.
    let later = send(&remote, "lead", "@receiver hello?");
    assert_eq!(overdue(&remote), [receiver(false, 1, id)]);
    age(&server, later, THRESHOLD);
    assert_eq!(overdue(&remote), [receiver(false, 2, later)]);

    read_to(&remote, "receiver", id);
    assert_eq!(overdue(&remote), [receiver(false, 1, later)]);
    read_to(&remote, "receiver", later);
    assert_eq!(overdue(&remote), []);
}

#[test]
fn a_broadcast_and_a_system_message_are_never_overdue() {
    let (server, remote) = conversation();
    let id = send(&remote, "lead", "to whom it may concern");
    age(&server, id, THRESHOLD * 10);
    assert_eq!(overdue(&remote), []);
    assert_eq!(check(&server), "");
}

#[test]
fn everyone_is_each_of_them_but_the_sender() {
    let (server, remote) = conversation();
    // Somebody else's, unread by the sender, so that its cursor is behind its
    // own message and only the rule keeps it out.
    send(&remote, "other", "something else");
    let id = send(&remote, "lead", "@all stop what you are doing");
    age(&server, id, THRESHOLD);
    let who: Vec<String> = overdue(&remote).into_iter().map(|one| one.0).collect();
    assert_eq!(who, ["receiver@here", "other@here"]);
    // One line for the two of them.
    let said = check(&server);
    assert!(
        said.contains(&format!(
            "saneha: your #{id} in eager-delta, to receiver@here, other@here, is still unread after 30m"
        )),
        "{said}"
    );
}

#[test]
fn a_recipient_that_left_is_away_and_a_closed_channel_has_nothing() {
    let (server, remote) = conversation();
    let id = send(&remote, "lead", "@receiver over to you");
    remote.leave("eager-delta", "receiver@here").expect("leave");
    age(&server, id, THRESHOLD);
    assert_eq!(overdue(&remote), [receiver(true, 1, id)]);
    let listing = stdout_of(
        "saneha participants",
        &server.run(&["participants", "eager-delta"]),
    );
    assert!(
        listing.ends_with(&format!(
            "\n\nreceiver@here is away and has not read #{id}, sent to them 30m ago"
        )),
        "{listing}"
    );
    let said = check(&server);
    assert!(said.contains("they are away"), "{said}");
    assert!(!said.contains("may not be listening"), "{said}");

    remote
        .close_channel("eager-delta", "lead@here")
        .expect("close");
    assert_eq!(overdue(&remote), []);
}

#[test]
fn participants_says_who_has_not_read_what_to_any_harness() {
    let (server, remote) = conversation();
    let first = send(&remote, "lead", "@receiver one");
    let plain = stdout_of(
        "saneha participants",
        &server.run(&["participants", "eager-delta"]),
    );
    age(&server, first, THRESHOLD * 4);
    let last = send(&remote, "other", "@receiver two");
    age(&server, last, THRESHOLD);
    let listing = stdout_of(
        "saneha participants",
        &server.run(&["participants", "eager-delta"]),
    );
    assert_eq!(
        listing,
        format!(
            "{plain}\n\nreceiver@here has not read 2 messages sent to them, #{first} to #{last}, \
             the first 2h ago"
        )
    );
    let json = stdout_of(
        "saneha participants --json",
        &server.run(&["participants", "eager-delta", "--json"]),
    );
    let json: serde_json::Value = serde_json::from_str(&json).expect("JSON");
    assert_eq!(json["overdue"][0]["recipient"], "receiver@here");
    assert_eq!(json["overdue"][0]["oldest"], first);
}

#[test]
fn check_tells_the_sender_once_and_nobody_else() {
    let (server, remote) = conversation();
    let id = send(&remote, "lead", "@receiver the secret plan");
    age(&server, id, 34 * 60);
    let said = check(&server);
    assert!(
        said.contains(&format!(
            "saneha: your #{id} in eager-delta, to receiver@here, is still unread after 34m — they \
             may not be listening"
        )),
        "{said}"
    );
    assert!(said.contains("did not type it"), "{said}");
    assert!(!said.contains("secret plan"), "{said}");
    assert_eq!(check(&server), "");

    // Having been told, the sender is not woken for it either.
    let mut waiting = wait(&server);
    server.wait_until_holding(1);
    std::thread::sleep(Duration::from_millis(600));
    assert!(waiting.running());
    waiting.stop();

    // Another one is another thing to say.
    let next = send(&remote, "lead", "@receiver still here");
    age(&server, next, THRESHOLD);
    let said = check(&server);
    assert!(
        said.contains(&format!("#{next} ")) && said.contains("as is 1 before it"),
        "{said}"
    );
    assert_eq!(check(&server), "");

    // What others sent is theirs to hear about.
    let theirs = send(&remote, "other", "@receiver from me");
    age(&server, theirs, THRESHOLD);
    assert!(!check(&server).contains("still unread"));
}

/// What is counted is bounded, and past the bound every surface says "or
/// more". Which is the newest is not bounded.
#[test]
fn a_long_backlog_is_counted_only_so_far_and_says_so() {
    let (server, remote) = conversation();
    let ids: Vec<i64> = (0..51)
        .map(|at| send(&remote, "lead", &format!("@receiver {at}")))
        .collect();
    let (first, last) = (ids[0], ids[50]);
    age(&server, last, THRESHOLD);
    age(&server, first, THRESHOLD * 4);
    let due = || {
        let list = remote.participant_list("eager-delta").expect("list");
        let one = list.overdue.into_iter().next().expect("one");
        (one.count, one.more, one.oldest, one.newest)
    };
    assert_eq!(due(), (50, true, ids[1], last));
    let listing = stdout_of(
        "saneha participants",
        &server.run(&["participants", "eager-delta"]),
    );
    assert!(
        listing.ends_with(&format!(
            "receiver@here has not read 50 or more messages sent to them, the last #{last} 30m ago"
        )),
        "{listing}"
    );
    let said = check(&server);
    assert!(said.contains("as are at least 49 before it"), "{said}");
    assert_eq!(check(&server), "");

    // At the bound exactly there is nothing more, and nothing is hedged.
    read_to(&remote, "receiver", first);
    assert_eq!(due(), (50, false, ids[1], last));
}

/// The sender's own message can be further back than what is counted, behind
/// what others sent since. It is overdue all the same, so it is said, and it
/// does not stop being so and be said again as more arrives.
#[test]
fn a_message_buried_under_what_others_sent_is_still_overdue_and_said_once() {
    let (server, remote) = conversation();
    let bury = |count: usize| {
        let mut id = 0;
        for at in 0..count {
            id = send(&remote, "other", &format!("@receiver {at}"));
        }
        age(&server, id, THRESHOLD);
    };
    let mine = send(&remote, "lead", "@receiver the one that matters");
    send(&remote, "lead", "@other not theirs");
    bury(60);
    let line =
        format!("your #{mine} in eager-delta, to receiver@here, is still unread after 30m —");
    let said = check(&server);
    assert!(said.contains(&line), "{said}");

    for _ in 0..2 {
        bury(5);
        // Those are unread to nobody but the receiver, so what the sender has
        // unread is announced and what it has overdue is not.
        let said = check(&server);
        assert!(!said.contains("still unread"), "{said}");
        let path = format!("/sessions/{SESSION}/unread");
        let body = server.raw("GET", &path, b"").1;
        let body: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        let due = &body["channels"][0]["overdue"];
        assert_eq!(due[0]["recipient"], "receiver@here");
        assert_eq!(
            (&due[0]["newest"], &due[0]["more"]),
            (&mine.into(), &true.into())
        );
    }

    read_to(&remote, "receiver", mine);
    let body = server
        .raw("GET", &format!("/sessions/{SESSION}/unread"), b"")
        .1;
    assert!(!body.contains("receiver@here"), "{body}");
}

/// What the viewer marks in its channel list: an agent that is present and
/// has not read. It is asked of the list, and of nothing else.
#[test]
fn the_channel_list_says_where_an_agent_that_is_present_has_something_overdue() {
    let (server, remote) = conversation();
    remote
        .create_channel(Some("calm-heron"), None)
        .expect("create");
    let marked = || -> Vec<String> {
        let listed = remote
            .list_channels(None)
            .expect("the channels")
            .into_iter();
        listed.filter(|c| c.overdue).map(|c| c.name).collect()
    };
    let here = ["eager-delta".to_string()];

    // Its own message is in front of what it has not read.
    let own = send(&remote, "receiver", "@all starting");
    read_to(&remote, "lead", own);
    read_to(&remote, "other", own);
    let id = send(&remote, "lead", "@receiver are you there");
    age(&server, id, THRESHOLD - 60);
    assert!(marked().is_empty());
    age(&server, id, THRESHOLD);
    assert_eq!(marked(), here);
    read_to(&remote, "receiver", id);
    assert!(marked().is_empty(), "a read ends it");

    // Somebody who left is not coming back to read it.
    let id = send(&remote, "lead", "@receiver over to you");
    age(&server, id, THRESHOLD);
    assert_eq!(marked(), here);
    remote.leave("eager-delta", "receiver@here").expect("leave");
    assert!(marked().is_empty());
    assert_eq!(overdue(&remote), [receiver(true, 1, id)]);

    // A person has a badge for it.
    join_in(&remote, "surdy", "web", saneha::api::VIEWER_HARNESS, None);
    let id = send(&remote, "lead", "@surdy it is done");
    age(&server, id, THRESHOLD);
    assert!(marked().is_empty());

    let id = send(&remote, "lead", "@other and you");
    age(&server, id, THRESHOLD);
    assert_eq!(marked(), here);
    remote
        .close_channel("eager-delta", "lead@here")
        .expect("close");
    assert!(marked().is_empty(), "a closed channel has nothing overdue");
}

#[test]
fn unread_and_overdue_are_said_together_and_neither_quiets_the_other() {
    let (server, remote) = conversation();
    let mine = send(&remote, "lead", "@receiver one");
    age(&server, mine, THRESHOLD);
    let theirs = send(&remote, "other", "hello");
    let (code, said) = wait(&server).finish();
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains(&format!("#{mine} in eager-delta")), "{said}");
    assert!(
        said.contains(&format!("1 unread in eager-delta, latest #{theirs}")),
        "{said}"
    );
    assert_eq!(said.matches("did not type it").count(), 1, "{said}");

    // A wake may be delivered late, so it quiets `check` about neither.
    let said = check(&server);
    assert!(said.contains("1 unread"), "{said}");
    assert!(said.contains("still unread"), "{said}");
    assert_eq!(check(&server), "");
    let mut waiting = wait(&server);
    server.wait_until_holding(1);
    std::thread::sleep(Duration::from_millis(600));
    assert!(waiting.running(), "and none of it is another wake");
    waiting.stop();
}

/// Half an hour away from the browser is an ordinary half hour, and an agent
/// can do nothing about it.
#[test]
fn a_person_who_has_not_read_wakes_nobody_and_is_still_said() {
    let (server, remote) = conversation();
    join_in(&remote, "surdy", "web", saneha::api::VIEWER_HARNESS, None);
    let id = send(&remote, "lead", "@surdy it is done");
    age(&server, id, THRESHOLD - 2);
    // It crosses during the hold, which goes on to its timeout.
    let mut command = server.command(&["hook", "wait", "--timeout", "4"]);
    let (code, said) = Hook::spawn(&mut command, "Stop").finish();
    assert_eq!((code, said.as_str()), (Some(0), ""));
    assert_eq!(overdue(&remote), [("surdy@web".to_string(), false, 1, id)]);

    let next = send(&remote, "lead", "@surdy @receiver and this");
    age(&server, next, THRESHOLD);
    let (code, said) = wait(&server).finish();
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("to receiver@here, is still"), "{said}");
    assert!(!said.contains("surdy@web"), "{said}");

    let said = check(&server);
    assert!(
        said.contains(&format!(
            "your #{next} in eager-delta, to surdy@web, is still unread after 30m, as is 1 \
             before it — a person, who has not opened it yet"
        )),
        "{said}"
    );
    let listing = stdout_of(
        "saneha participants",
        &server.run(&["participants", "eager-delta"]),
    );
    assert!(listing.contains("surdy@web has not read 2"), "{listing}");
}

/// Nothing is written at a crossing, so nothing but the clock can end the
/// hold.
#[test]
fn an_idle_sender_is_woken_when_its_message_crosses_during_the_hold() {
    let (server, remote) = conversation();
    let id = send(&remote, "lead", "@receiver are you there");
    age(&server, id, THRESHOLD - 3);
    let mut waiting = wait(&server);
    server.wait_until_holding(1);
    assert!(waiting.running(), "it was not overdue yet");
    let (code, said) = waiting.finish();
    assert_eq!(code, Some(2), "{said}");
    assert!(
        said.starts_with(&format!(
            "saneha: your #{id} in eager-delta, to receiver@here, is still unread after 30m"
        )),
        "{said}"
    );
    assert_eq!(server.held_waits(), 0);
}

#[test]
fn a_message_read_during_the_hold_wakes_nobody() {
    let (server, remote) = conversation();
    let id = send(&remote, "lead", "@receiver are you there");
    age(&server, id, THRESHOLD - 3);
    let mut waiting = wait(&server);
    server.wait_until_holding(1);
    read_to(&remote, "receiver", id);
    std::thread::sleep(Duration::from_secs(4));
    assert!(waiting.running());
    waiting.stop();
}

#[test]
fn ten_messages_to_one_dead_recipient_are_one_wake() {
    let (server, remote) = conversation();
    let ids: Vec<i64> = (0..10)
        .map(|at| send(&remote, "lead", &format!("@receiver {at}")))
        .collect();
    let (first, last) = (ids[0], ids[9]);
    // The first is overdue, and the rest become so one or two at a time over
    // the next few seconds, which is what ten crossings are.
    for id in ids.iter().skip(1).rev() {
        age(&server, *id, THRESHOLD - 1 - (id - first) / 3);
    }
    age(&server, first, THRESHOLD);

    let (code, said) = wait(&server).finish();
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("may not be listening"), "{said}");

    // The turn that wake started ends, and the other nine go by.
    let mut waiting = wait(&server);
    server.wait_until_holding(1);
    let deadline = Instant::now() + PATIENCE;
    while overdue(&remote) != [receiver(false, 10, last)] {
        assert!(Instant::now() < deadline, "they did not all cross");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1200));
    assert!(waiting.running(), "one silent recipient is one wake");
    waiting.stop();

    // A busy sender still hears of the nine, in one line.
    let said = check(&server);
    assert!(
        said.contains(&format!("#{last} in eager-delta")) && said.contains("as are 9 before it"),
        "{said}"
    );
    assert_eq!(check(&server), "");

    // It came back, read, and stopped again: that is worth another.
    read_to(&remote, "receiver", last);
    let next = send(&remote, "lead", "@receiver and now");
    age(&server, next, THRESHOLD);
    let (code, said) = wait(&server).finish();
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains(&format!("#{next} in eager-delta")), "{said}");
}

/// The route itself: a hold ends for what the caller does not know, holds for
/// what it does, and is never ended by this for a caller that did not ask.
#[test]
fn a_hold_ends_only_for_the_overdue_a_caller_asked_about() {
    let (server, remote) = conversation();
    let id = send(&remote, "lead", "@receiver one");
    age(&server, id, THRESHOLD);
    let held = |query: &str| {
        let started = Instant::now();
        let path = format!("/sessions/{SESSION}/unread?hold=1{query}");
        let (status, body) = server.raw("GET", &path, b"");
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"overdue\":[{"), "{body}");
        started.elapsed() >= Duration::from_millis(900)
    };
    assert!(!held("&known_overdue="));
    assert!(!held(&format!("&known_overdue=eager-delta:{}", id - 1)));
    assert!(held(&format!("&known_overdue=eager-delta:{id}")));
    assert!(held(""));
    let path = format!("/sessions/{SESSION}/unread?known_overdue=nonsense");
    assert_eq!(server.raw("GET", &path, b"").0, 400);
}

#[test]
fn the_threshold_is_the_servers_and_health_says_it() {
    let server = TestServer::start();
    let health = server.remote().health().expect("health");
    assert_eq!(health.overdue_after_minutes, Some(30));

    let server = TestServer::start_with(
        saneha::server::Options {
            overdue_after_minutes: 5,
            ..Default::default()
        },
        |_| {},
    );
    let remote = server.remote();
    let health = remote.health().expect("health");
    assert_eq!(health.overdue_after_minutes, Some(5));
    remote
        .create_channel(Some("eager-delta"), None)
        .expect("create");
    join(&remote, "lead", None);
    join(&remote, "receiver", None);
    let id = send(&remote, "lead", "@receiver one");
    age(&server, id, 5 * 60);
    assert_eq!(overdue(&remote), [receiver(false, 1, id)]);

    let refused = server.run(&["serve", "--overdue-after", "0"]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("overdue-after"));
}
