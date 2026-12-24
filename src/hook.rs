//! `saneha hook`: what a harness runs by itself, so that being told there is
//! something unread does not depend on the model remembering to ask (ADR-0013).
//!
//! Two verbs, one per moment. `check` runs after a tool call and is how a busy
//! session finds out; `wait` is started at the end of every turn, is held, and
//! exits 2 when something arrives, which is what wakes an idle one.
//!
//! These run in every session on the machine, most of which have never heard
//! of saneha. So the rule over all of it is that nothing here may be noticed
//! by a session that is not in a channel: no server, no channel, or anything
//! at all going wrong is exit 0 and not a byte printed.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{IsTerminal, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{Participant, SessionUnread, MAX_HOLD};
use crate::client::{Remote, SessionAnswer};
use crate::identity::{has_gone, process_start};

/// How long a request that is not held may take. `check` stands between a
/// session and its next step, so this is the most it can ever cost one.
const LOOK: Duration = Duration::from_secs(2);

/// How long `check` leaves a server alone after failing to reach it. Without
/// this a laptop away from its server would pay [`LOOK`] on every tool call of
/// every session.
const LEAVE_ALONE: Duration = Duration::from_secs(60);

/// How long the same unread message goes without being announced again.
const REPEAT_AFTER: u64 = 10 * 60;

/// How long a verb's own unread line quiets the hooks about the same message.
///
/// Only long enough to cover the `check` that runs beside the same tool result.
/// A verb cannot tell whom it told: a subagent's shell carries the session id
/// of its parent, which never sees the line.
const QUIET_AFTER_A_VERB: u64 = 60;

/// How long `check` or a verb waits for a record another process has locked.
/// The lock is held for one read and one write, so this is for a holder that
/// was stopped in the middle.
const LOCK_PATIENCE: Duration = Duration::from_secs(1);

/// How many times one message may wake an idle session. A wake costs a model
/// turn, and an agent that has ended three of them without reading has decided.
const MOST_WAKES: u32 = 3;

/// The longest gap between attempts while a held wait's server is away.
const LONGEST_BACKOFF: Duration = Duration::from_secs(30);

/// How often a held wait looks whether the harness that started it is still
/// there.
const PARENT_CHECK: Duration = Duration::from_secs(5);

/// How long the files of a session nobody has heard from are kept.
const KEEP_FILES: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What Claude Code sets `CLAUDE_CODE_ENTRYPOINT` to under `claude -p`. Seen
/// in a hook's environment on 2.1.357 and in none of its documentation.
const PRINT_MODE: &str = "sdk-cli";

/// The exit code that wakes, as Claude Code's `asyncRewake` reads it.
const WAKE: u8 = 2;

/// What a hook is told on standard input, as much of it as is read here.
///
/// Each field is read on its own, so one whose type is not the expected one
/// costs that field and no other. Losing `agent_id` because something beside it
/// changed shape would start telling subagents.
#[derive(Debug, Default, PartialEq, Eq)]
struct Input {
    session_id: Option<String>,
    hook_event_name: Option<String>,
    /// Whether the hook fired inside a subagent. Any value at all says so.
    in_a_subagent: bool,
}

impl Input {
    fn of(raw: &[u8]) -> Input {
        let input: Value = serde_json::from_slice(raw).unwrap_or_default();
        let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_string);
        Input {
            session_id: text("session_id"),
            hook_event_name: text("hook_event_name"),
            in_a_subagent: input.get("agent_id").is_some_and(|id| !id.is_null()),
        }
    }
}

/// The session a hook fired in, and which event it was.
struct Fired {
    session: String,
    event: String,
}

/// Who a hook is running for, or nothing when there is nobody to tell.
///
/// A subagent carries its parent's session id, so a notice given to one would
/// be spent on an agent that is not in the channel, and the one that is would
/// never hear it. It gets nothing, and the session is told after its own next
/// tool call.
fn fired() -> Option<Fired> {
    let mut raw = Vec::new();
    let mut stdin = std::io::stdin();
    if !stdin.is_terminal() {
        let _ = stdin.read_to_end(&mut raw);
    }
    let input = Input::of(&raw);
    if input.in_a_subagent {
        return None;
    }
    let session = input
        .session_id
        .or_else(|| crate::identity::session_id("claude"))?;
    if !can_be_a_file_name(&session) {
        return None;
    }
    Some(Fired {
        session,
        event: input
            .hook_event_name
            .unwrap_or_else(|| "PostToolUse".to_string()),
    })
}

/// Whether a session id can be the path in a URL and the file name it becomes.
fn can_be_a_file_name(session: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    !session.is_empty() && session.len() <= 128 && session.chars().all(plain)
}

/// `saneha hook check`: one quick look, and a line for the model when there is
/// something it has not been told about.
pub fn check() -> ExitCode {
    if let Some((event, notice)) = look_once() {
        let answer = serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": event,
                "additionalContext": notice,
            }
        });
        let _ = writeln!(std::io::stdout(), "{answer}");
    }
    ExitCode::SUCCESS
}

fn look_once() -> Option<(String, String)> {
    let fired = fired()?;
    let remote = Remote::from_env().ok()?;
    let files = Files::of(&fired.session)?;
    if files.left_alone(remote.base_url()) {
        return None;
    }
    let channels = match remote.session_unread(&fired.session, &[], None, LOOK) {
        Ok(SessionAnswer::Channels(channels)) => channels,
        Ok(SessionAnswer::Later) => {
            files.leave_alone(remote.base_url());
            return None;
        }
        Err(_) => return None,
    };
    let claimed = files.claim(Telling::Busy, &channels, LOCK_PATIENCE)?;
    Some((fired.event, notice(&claimed.due)?))
}

/// `saneha hook wait`: held until something for this session arrives in any of
/// its channels, then says so on standard error and exits 2.
pub fn wait(timeout: Duration, hold: Option<u64>) -> ExitCode {
    match held(timeout, hold) {
        Some(notice) => {
            let _ = writeln!(std::io::stderr(), "{notice}");
            ExitCode::from(WAKE)
        }
        None => ExitCode::SUCCESS,
    }
}

fn held(timeout: Duration, hold: Option<u64>) -> Option<String> {
    // `claude -p` does not exit while an `asyncRewake` hook is running, so a
    // held wait would hang every script whose session had joined a channel.
    if std::env::var("CLAUDE_CODE_ENTRYPOINT").is_ok_and(|entry| entry == PRINT_MODE) {
        return None;
    }
    let deadline = Instant::now() + timeout;
    let started_by = parent();
    let fired = fired()?;
    let remote = Remote::from_env().ok()?;

    // Before anything is locked or written, so a session in no channel leaves
    // no trace of having been asked about.
    let mut channels = match remote.session_unread(&fired.session, &[], None, LOOK) {
        Ok(SessionAnswer::Channels(channels)) if !channels.is_empty() => channels,
        _ => return None,
    };
    let files = Files::of(&fired.session)?;
    let _only = files.only_waiter()?;
    end_with(started_by);

    let most = hold.unwrap_or(MAX_HOLD).clamp(1, MAX_HOLD);
    let mut backoff = Duration::from_millis(250);
    loop {
        // Left, or closed, or deleted: nothing here is this session's to wait
        // for, and an ending is not worth a turn.
        if channels.is_empty() {
            return None;
        }
        // Nobody is kept waiting by this, so a locked record is waited for as
        // long as a message would be.
        let patience = deadline.saturating_duration_since(Instant::now());
        let claimed = files.claim(Telling::Idle, &channels, patience)?;
        if let Some(notice) = notice(&claimed.due) {
            return Some(notice);
        }

        let left = deadline.saturating_duration_since(Instant::now()).as_secs();
        if left == 0 {
            return None;
        }
        let hold = most.min(left).min(claimed.next_due.unwrap_or(most)).max(1);
        let known: Vec<(&str, i64)> = channels
            .iter()
            .filter_map(|channel| Some((channel.channel.as_str(), channel.newest?)))
            .collect();

        let asked = Instant::now();
        // Each request works out the session's channels afresh, so one joined
        // while this is held is waited on from the next request: within
        // `MAX_HOLD`, a minute.
        match remote.session_unread(
            &fired.session,
            &known,
            Some(hold),
            Duration::from_secs(hold + 10),
        ) {
            Ok(SessionAnswer::Channels(now)) => {
                let nothing_new = now == channels;
                channels = now;
                backoff = Duration::from_millis(250);
                // The server holds until there is news, so an instant answer
                // with none is a disagreement; it must not become a spin.
                if nothing_new && asked.elapsed() < Duration::from_millis(500) {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            // A restart, or a laptop between networks. Giving up here would
            // leave the session deaf until its next turn ended, and nobody is
            // kept waiting by this, so it is ridden out until the timeout.
            Ok(SessionAnswer::Later) => {
                std::thread::sleep(backoff.min(Duration::from_secs(left)));
                backoff = (backoff * 2).min(LONGEST_BACKOFF);
            }
            Err(_) => return None,
        }
    }
}

/// The process that started this one, where there is such a thing to ask.
fn parent() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(std::os::unix::process::parent_id())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Ends this process, quietly, once the harness that started it has gone.
///
/// A waiter that outlives its harness holds the lock on a session it can no
/// longer wake, and a `--resume` of that session keeps its id: every waiter
/// the resumed session started would find a live holder and stand down. The
/// lock is the kernel's and goes with the process.
///
/// The parent is the harness for an entry `init` wrote. One written by hand may
/// leave a shell between the two, which outlives the harness and hides that it
/// went, so a harness that publishes another pid is watched as well. That asks
/// `ps`, which is why the ordinary case does not, and where `ps` cannot say
/// when it started the parent is all there is to go by.
fn end_with(started_by: Option<u32>) {
    let Some(started_by) = started_by else {
        return;
    };
    // An orphan is handed to pid 1, so a parent that was already 1 is a harness
    // that went before this looked, and one that would never be seen to go. The
    // exception is a container whose first process is the harness, and it says
    // so in the pid it publishes.
    let published = std::env::var("CLAUDE_PID")
        .ok()
        .and_then(|pid| pid.parse::<u32>().ok());
    let orphaned = started_by == 1 && published != Some(1);
    std::thread::spawn(move || {
        let harness = published
            .filter(|pid| *pid != started_by)
            .and_then(|pid| Some((pid, process_start(pid)?)));
        let harness_gone = || {
            harness
                .as_ref()
                .is_some_and(|(pid, since)| has_gone(*pid, since))
        };
        while !orphaned && parent() == Some(started_by) && !harness_gone() {
            std::thread::sleep(PARENT_CHECK);
        }
        std::process::exit(0);
    });
}

/// The words of every notice, whoever gives it: how many in which channel, the
/// newest and its author where that is known, and the `read` that takes them.
///
/// `named` is the name that read has to pass. A verb leaves it out where a bare
/// one would find the same participant; a hook always says it, because the
/// environment the agent will run it in is not the one the hook can see.
pub fn pointer(
    channel: &str,
    unread: &str,
    latest: Option<(i64, Option<&str>)>,
    named: Option<&str>,
) -> String {
    let latest = latest.map_or_else(String::new, |(id, from)| {
        format!(", latest #{id} from {}", from.unwrap_or("somebody"))
    });
    let named = named.map_or_else(String::new, |name| format!(" --as {name}"));
    format!("{unread} unread in {channel}{latest} — saneha read {channel}{named}")
}

/// Records that a verb has just told this session of `newest`, so the hooks
/// do not say it again straight after (ADR-0013). It counts as a notice beside
/// a tool result, but a short one: see [`QUIET_AFTER_A_VERB`].
///
/// Only for the session's own participant: a verb run as somebody else told the
/// agent about that one's messages, and the session's own are still news.
///
/// Only where a hook on this host has already made the state directory. The
/// session's own file is made if it is missing, since the first message of a
/// session is the one most likely to be said twice; but a host with no hooks
/// is left without a trace of them.
///
/// Every failure is silence, and costs one line said twice.
pub fn told_by_a_verb(channel: &str, me: &Participant, newest: i64) {
    let Some(session) = crate::identity::session_id("claude") else {
        return;
    };
    if me.session_id.as_ref() != Some(&session) || !can_be_a_file_name(&session) {
        return;
    }
    if let Some(files) = Files::of(&session).filter(|files| files.directory.is_dir()) {
        let _ = files.told(channel, newest);
    }
}

/// What the model is shown: where, how much, from whom, and how to read it.
/// Never what was said, because only `read` moves a cursor, and never as if
/// the person had said it.
fn notice(due: &[SessionUnread]) -> Option<String> {
    if due.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = due
        .iter()
        .map(|channel| {
            let line = pointer(
                &channel.channel,
                &channel.unread.to_string(),
                channel.newest.map(|id| (id, channel.from.as_deref())),
                channel.identity.split('@').next(),
            );
            format!("saneha: {line}")
        })
        .collect();
    lines.push(
        "(An automatic notice from saneha, the channel other agents write to. The person at \
         this session did not type it.)"
            .to_string(),
    );
    Some(lines.join("\n"))
}

/// Which of the two is telling the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Telling {
    /// `check`, beside a tool result.
    Busy,
    /// `wait`, waking it.
    Idle,
}

/// One announcement: of which message, when, and how many times by now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    id: i64,
    at: u64,
    times: u32,
    /// Whether it was a verb that said it, to whoever ran the verb.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_a_verb: bool,
}

impl Mark {
    /// When what it announced may be announced again.
    fn over(&self) -> u64 {
        let quiet = match self.by_a_verb {
            true => QUIET_AFTER_A_VERB,
            false => REPEAT_AFTER,
        };
        self.at.saturating_add(quiet)
    }
}

/// What a session has been told about one channel, by each of the two.
///
/// They are kept apart because they are not worth the same. A notice beside a
/// tool result is documented to be one the model reads next, so it quiets
/// both. A wake that fires while a turn is still running is delivered when the
/// harness sees fit, which its documentation does not say, and a held wait
/// hears of a message before the next tool call does; if a wake quieted
/// `check` and was then delivered late, the busy session would be told last by
/// the pair that exists to tell it first. So a wake quiets only other wakes,
/// and the most that costs is one line said twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Told {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    busy: Option<Mark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    idle: Option<Mark>,
}

impl Told {
    /// Seconds until `newest` may be announced: 0 is now, `None` is never.
    ///
    /// Marks are compared for being this message and not for being older than
    /// it, so a channel deleted and made again under the same name, whose ids
    /// start over, is not silenced by what the first one reached.
    fn due_in(&self, telling: Telling, newest: i64, now: u64) -> Option<u64> {
        let of = |mark: Option<Mark>| mark.filter(|mark| mark.id == newest);
        let (busy, idle) = (of(self.busy), of(self.idle));
        let over = |mark: Option<Mark>| mark.map(|mark| mark.over());
        let quiet_until = match telling {
            Telling::Busy => over(busy),
            Telling::Idle => {
                if idle.is_some_and(|mark| mark.times >= MOST_WAKES) {
                    return None;
                }
                over(busy).max(over(idle))
            }
        };
        Some(quiet_until.map_or(0, |until| until.saturating_sub(now)))
    }

    fn mark(&mut self, telling: Telling, newest: i64, now: u64) {
        let slot = match telling {
            Telling::Busy => &mut self.busy,
            Telling::Idle => &mut self.idle,
        };
        let before = slot.filter(|mark| mark.id == newest);
        *slot = Some(Mark {
            id: newest,
            at: now,
            times: before.map_or(0, |mark| mark.times) + 1,
            by_a_verb: false,
        });
    }

    /// Marks what a verb said, and answers whether that changed anything.
    ///
    /// It never puts off what the hooks would say. A message already marked
    /// keeps its mark, and a newer one takes over the time of a verb's mark no
    /// hook has spoken since; otherwise a subagent that kept using the channel
    /// would keep the hooks from the session it belongs to for good.
    fn mark_by_a_verb(&mut self, newest: i64, now: u64) -> bool {
        let at = match self.busy {
            Some(mark) if mark.id == newest => return false,
            Some(mark) if mark.by_a_verb => mark.at,
            _ => now,
        };
        self.busy = Some(Mark {
            id: newest,
            at,
            times: 1,
            by_a_verb: true,
        });
        true
    }
}

/// What a claim came away with.
struct Claimed {
    /// The channels to announce, already recorded as announced.
    due: Vec<SessionUnread>,
    /// Seconds until something held back now may be said again.
    next_due: Option<u64>,
}

/// The files kept for one session, beside each other in the state directory.
struct Files {
    directory: PathBuf,
    session: String,
}

impl Files {
    fn of(session: &str) -> Option<Files> {
        Some(Files {
            directory: directory()?,
            session: session.to_string(),
        })
    }

    fn path(&self, extension: &str) -> PathBuf {
        self.directory.join(format!("{}.{extension}", self.session))
    }

    fn open(&self, extension: &str) -> Option<File> {
        std::fs::create_dir_all(&self.directory).ok()?;
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path(extension))
            .ok()
    }

    /// Decides what is worth saying and records that it was said, as one step
    /// under a lock: parallel tool calls run their hooks at the same time, and
    /// one message is one notice.
    ///
    /// `None` when the record cannot be kept, or stays locked for `patience`. Saying nothing is the safe half
    /// of that: a session told with nothing written down would be told again
    /// after every tool call.
    fn claim(
        &self,
        telling: Telling,
        channels: &[SessionUnread],
        patience: Duration,
    ) -> Option<Claimed> {
        // Nothing unread and nothing on file is the ordinary case, and it
        // writes nothing.
        if channels.iter().all(|channel| channel.newest.is_none()) && !self.path("json").exists() {
            return Some(Claimed {
                due: Vec::new(),
                next_due: None,
            });
        }
        let (file, before) = self.record(patience)?;
        let now = now()?;
        // Only what is still unread is carried over, so reading a channel, or
        // leaving it, clears what was said about it.
        let mut after = BTreeMap::new();
        let mut due = Vec::new();
        let mut next_due: Option<u64> = None;
        for channel in channels {
            let Some(newest) = channel.newest else {
                continue;
            };
            let mut told = before.get(&channel.channel).copied().unwrap_or_default();
            match told.due_in(telling, newest, now) {
                Some(0) => {
                    told.mark(telling, newest, now);
                    due.push(channel.clone());
                }
                Some(wait) => next_due = Some(next_due.map_or(wait, |next| next.min(wait))),
                None => {}
            }
            after.insert(channel.channel.clone(), told);
        }

        if after != before {
            keep(file, &after)?;
        }
        Some(Claimed { due, next_due })
    }

    /// Records a notice given by something other than a claim, under the same
    /// lock. The other channels are left as they are: nothing was asked about
    /// them.
    fn told(&self, channel: &str, newest: i64) -> Option<()> {
        let (file, mut told) = self.record(LOCK_PATIENCE)?;
        let now = now()?;
        let entry = told.entry(channel.to_string()).or_default();
        if !entry.mark_by_a_verb(newest, now) {
            return Some(());
        }
        keep(file, &told)
    }

    /// What the session has been told, and the file it is kept in, locked until
    /// that is dropped.
    fn record(&self, patience: Duration) -> Option<(File, BTreeMap<String, Told>)> {
        if !self.path("json").exists() {
            self.forget_old_sessions();
        }
        let mut file = self.open("json")?;
        lock_within(&file, patience)?;
        let mut raw = Vec::new();
        file.read_to_end(&mut raw).ok()?;
        // A record that is not one, whatever it holds, is one notice said
        // twice and not a fault. It is read as bytes so that this is true of
        // bytes that are not text: a record nothing would ever rewrite is a
        // session nothing would ever tell again.
        let told = serde_json::from_slice(&raw).unwrap_or_default();
        Some((file, told))
    }

    /// The lock that makes this the session's one waiter, or `None` when
    /// another holds it. It is the kernel's, so it cannot be left behind by a
    /// waiter that was killed.
    fn only_waiter(&self) -> Option<File> {
        let mut file = self.open("wait")?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock | TryLockError::Error(_)) => return None,
        }
        // For a person looking, and so the file's age is this waiter's.
        let _ = file.set_len(0);
        let _ = writeln!(file, "{}", std::process::id());
        Some(file)
    }

    fn unreachable(&self) -> PathBuf {
        self.directory.join("unreachable")
    }

    /// Whether this server failed to answer a moment ago.
    fn left_alone(&self, server: &str) -> bool {
        let path = self.unreachable();
        age(&path).is_some_and(|age| age < LEAVE_ALONE)
            && std::fs::read_to_string(&path).is_ok_and(|said| said == server)
    }

    fn leave_alone(&self, server: &str) {
        let _ = std::fs::create_dir_all(&self.directory);
        let _ = std::fs::write(self.unreachable(), server);
    }

    fn forget_old_sessions(&self) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if age(&path).is_some_and(|age| age > KEEP_FILES) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Takes the lock on a record, or gives up once `patience` has run out.
fn lock_within(file: &File, patience: Duration) -> Option<()> {
    let started = Instant::now();
    let mut pause = Duration::from_millis(5);
    loop {
        match file.try_lock() {
            Ok(()) => return Some(()),
            Err(TryLockError::Error(_)) => return None,
            Err(TryLockError::WouldBlock) => {}
        }
        let left = patience.saturating_sub(started.elapsed());
        if left.is_zero() {
            return None;
        }
        std::thread::sleep(pause.min(left));
        pause = (pause * 2).min(Duration::from_millis(100));
    }
}

/// Writes a record over the one in the file, and lets go of its lock.
fn keep(mut file: File, told: &BTreeMap<String, Told>) -> Option<()> {
    let body = serde_json::to_vec(told).ok()?;
    file.set_len(0).ok()?;
    file.rewind().ok()?;
    file.write_all(&body).ok()
}

fn now() -> Option<u64> {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_secs())
}

fn age(path: &Path) -> Option<Duration> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    SystemTime::now().duration_since(modified).ok()
}

/// `$XDG_STATE_HOME/saneha/hooks`, falling back to
/// `$HOME/.local/state/saneha/hooks`: state and not configuration, since
/// losing it costs one notice said twice.
fn directory() -> Option<PathBuf> {
    let set = |key: &str| {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    set("XDG_STATE_HOME")
        .or_else(|| set("HOME").map(|home| home.join(".local").join("state")))
        .map(|state| state.join("saneha").join("hooks"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unread(channel: &str, newest: i64) -> SessionUnread {
        SessionUnread {
            channel: channel.to_string(),
            identity: "beta@here".to_string(),
            unread: 1,
            newest: Some(newest),
            from: Some("alpha@there".to_string()),
        }
    }

    fn files(directory: &Path) -> Files {
        Files {
            directory: directory.to_path_buf(),
            session: "a-session".to_string(),
        }
    }

    #[test]
    fn a_notice_beside_a_tool_result_quiets_both_and_a_wake_quiets_only_wakes() {
        let mut told = Told::default();
        assert_eq!(told.due_in(Telling::Idle, 5, 1000), Some(0));
        told.mark(Telling::Idle, 5, 1000);
        assert_eq!(told.due_in(Telling::Idle, 5, 1000), Some(REPEAT_AFTER));
        assert_eq!(told.due_in(Telling::Busy, 5, 1000), Some(0));

        let mut told = Told::default();
        told.mark(Telling::Busy, 5, 1000);
        assert_eq!(
            told.due_in(Telling::Busy, 5, 1100),
            Some(REPEAT_AFTER - 100)
        );
        assert_eq!(
            told.due_in(Telling::Idle, 5, 1100),
            Some(REPEAT_AFTER - 100)
        );
        // Something newer is news to both.
        assert_eq!(told.due_in(Telling::Busy, 6, 1100), Some(0));
        assert_eq!(told.due_in(Telling::Idle, 6, 1100), Some(0));
    }

    #[test]
    fn a_verb_quiets_the_hooks_for_a_minute_however_often_it_is_run() {
        for telling in [Telling::Busy, Telling::Idle] {
            let mut told = Told::default();
            assert!(told.mark_by_a_verb(5, 1000));
            assert_eq!(told.due_in(telling, 5, 1000), Some(QUIET_AFTER_A_VERB));
            assert!(!told.mark_by_a_verb(5, 1040));
            // Nor does a newer message start the minute again.
            assert!(told.mark_by_a_verb(6, 1050));
            assert_eq!(told.due_in(telling, 6, 1050), Some(10));
            assert_eq!(told.due_in(telling, 6, 1060), Some(0));

            // Once a hook has spoken its own ten minutes hold, verb or no verb.
            told.mark(Telling::Busy, 6, 1060);
            assert!(!told.mark_by_a_verb(6, 1100));
            assert_eq!(told.due_in(telling, 6, 1100), Some(REPEAT_AFTER - 40));
            assert_eq!(told.due_in(telling, 6, 1060 + REPEAT_AFTER), Some(0));
        }
    }

    #[test]
    fn one_message_wakes_a_session_three_times_and_no_more() {
        let mut told = Told::default();
        let mut now = 1000;
        for _ in 0..MOST_WAKES {
            assert_eq!(told.due_in(Telling::Idle, 5, now), Some(0));
            told.mark(Telling::Idle, 5, now);
            now += REPEAT_AFTER;
        }
        assert_eq!(told.due_in(Telling::Idle, 5, now), None);
        assert_eq!(told.due_in(Telling::Idle, 6, now), Some(0));
    }

    #[test]
    fn a_channel_made_again_under_the_same_name_is_not_silenced_by_the_first() {
        let mut told = Told::default();
        told.mark(Telling::Busy, 156, 1000);
        assert_eq!(told.due_in(Telling::Busy, 2, 1000), Some(0));
    }

    #[test]
    fn a_claim_is_made_once_and_reading_clears_it() {
        let home = tempfile::tempdir().expect("temporary directory");
        let files = files(home.path());
        let claim = |channels: &[SessionUnread]| {
            files
                .claim(Telling::Busy, channels, LOCK_PATIENCE)
                .expect("a claim")
                .due
                .len()
        };
        assert_eq!(claim(&[unread("brisk-otter", 5)]), 1);
        assert_eq!(claim(&[unread("brisk-otter", 5)]), 0);
        assert_eq!(
            claim(&[unread("brisk-otter", 5), unread("calm-heron", 1)]),
            1
        );

        let mut read = unread("brisk-otter", 5);
        read.newest = None;
        assert_eq!(claim(&[read]), 0);
        let kept = std::fs::read_to_string(files.path("json")).expect("the record");
        assert_eq!(kept, "{}");
    }

    #[test]
    fn what_a_verb_said_is_not_claimed_and_the_other_channels_still_are() {
        let home = tempfile::tempdir().expect("temporary directory");
        let files = files(home.path());
        let claim = |telling, channels: &[SessionUnread]| {
            let claimed = files
                .claim(telling, channels, LOCK_PATIENCE)
                .expect("a claim");
            claimed.due.len()
        };
        let both = [unread("brisk-otter", 5), unread("calm-heron", 1)];
        files.told("brisk-otter", 5).expect("recorded");
        assert_eq!(claim(Telling::Idle, &both), 1);
        assert_eq!(claim(Telling::Busy, &both), 1);
        // Saying it again leaves what is known of the other as it was.
        files.told("brisk-otter", 5).expect("recorded");
        assert_eq!(claim(Telling::Busy, &both), 0);
        assert_eq!(claim(Telling::Busy, &[unread("brisk-otter", 6)]), 1);
    }

    #[test]
    fn a_record_that_cannot_be_read_is_started_again() {
        let home = tempfile::tempdir().expect("temporary directory");
        let files = files(home.path());
        for broken in [&b"{\"brisk-ot"[..], b"[1, 2]", b"\xff\xfe\x00\x9f not text"] {
            std::fs::write(files.path("json"), broken).expect("break the record");
            let claim = || {
                files
                    .claim(Telling::Busy, &[unread("brisk-otter", 5)], LOCK_PATIENCE)
                    .expect("a claim")
                    .due
                    .len()
            };
            assert_eq!(claim(), 1, "{broken:?}");
            assert_eq!(claim(), 0, "{broken:?} was not written over");
        }
    }

    #[test]
    fn a_field_of_the_wrong_type_costs_only_itself() {
        let input = Input::of(br#"{"session_id": "s", "hook_event_name": 7, "agent_id": "a"}"#);
        assert_eq!(input.session_id.as_deref(), Some("s"));
        assert_eq!(input.hook_event_name, None);
        assert!(input.in_a_subagent);
        assert!(Input::of(br#"{"session_id": [], "agent_id": 12}"#).in_a_subagent);
        assert!(!Input::of(br#"{"session_id": "s", "agent_id": null}"#).in_a_subagent);
        assert_eq!(Input::of(b"[]"), Input::default());
    }

    #[test]
    fn a_server_is_left_alone_only_where_it_was_the_one_that_failed() {
        let home = tempfile::tempdir().expect("temporary directory");
        let files = files(home.path());
        assert!(!files.left_alone("http://a"));
        files.leave_alone("http://a");
        assert!(files.left_alone("http://a"));
        assert!(!files.left_alone("http://b"));
    }
}
