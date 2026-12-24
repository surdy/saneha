//! Who the caller is: the `name@host` identity a join claims, worked out from
//! the host, the harness and the project the command was run in.
//!
//! Identity is `name@host`. The host is the short hostname of the host it
//! runs on, lowercased. The name is `--as`, else `SANEHA_AS`, else
//! `<repo-basename>-<harness>`. The harness is recognised from an environment
//! marker, overridden by `--harness`, and is `unknown` when nothing matches.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::store::sanitize;

/// The environment variable that names the participant outright, ahead of any
/// derived name but behind `--as`.
pub const AS_ENV: &str = "SANEHA_AS";

/// The harness recorded when no marker matches and none was given. It is a
/// real value rather than a null so an identity always reads the same way.
pub const UNKNOWN_HARNESS: &str = "unknown";

/// The host recorded when this one will not say what it is called.
const UNKNOWN_HOST: &str = "localhost";

/// One harness and the environment it leaves behind. Adding a harness is one
/// entry here: the id that goes into an identity, the variable whose presence
/// means "running inside this", the variable holding the id of the session in
/// progress, and the variable holding the pid of the harness itself.
#[derive(Debug, Clone, Copy)]
pub struct HarnessMarker {
    /// The id that appears in a derived name and in the participant record.
    pub id: &'static str,
    /// Set, and not empty, when running inside this harness.
    pub env: &'static str,
    /// Where this harness publishes the id of the session in progress.
    pub session_env: Option<&'static str>,
    /// Where this harness publishes its own process id.
    ///
    /// This is the process that lives as long as the session does. It is not
    /// the parent of the `saneha` process: a harness that runs commands
    /// through a shell gives each one a fresh, short-lived parent, and a
    /// person at a terminal gives every command the same shell, which outlives
    /// the harness entirely. Either way the parent answers a different
    /// question from the one a join is asking.
    pub pid_env: Option<&'static str>,
    /// What this harness's own process is called, for one that publishes no
    /// pid: it is then looked for among the processes that started this one.
    pub process: Option<&'static str>,
}

/// The harnesses this build recognises, tried in order.
///
/// Codex's were read out of a running 0.180.0 (docs/codex-findings.md). Its
/// `CODEX_SESSION_ID` is the session's and not the thread's, so a subagent
/// carries its parent's, as under Claude Code; a Codex too old to publish it is
/// recognised and has no session.
///
/// Copilot CLI leaves something behind too, but not something this project has
/// verified, and guessing at a name would detect the wrong thing rather than
/// nothing. When it is confirmed it is one more entry, and nothing else changes.
pub const HARNESSES: &[HarnessMarker] = &[
    HarnessMarker {
        id: "codex",
        env: "CODEX_THREAD_ID",
        session_env: Some("CODEX_SESSION_ID"),
        pid_env: None,
        process: Some("codex"),
    },
    HarnessMarker {
        id: "claude",
        env: "CLAUDECODE",
        session_env: Some("CLAUDE_CODE_SESSION_ID"),
        pid_env: Some("CLAUDE_PID"),
        process: None,
    },
];

/// Several harnesses left their markers here, and which of them is running this
/// could not be told.
#[derive(Debug)]
pub struct Undecided;

/// The harness this process is running inside, or `None` if nothing matched.
///
/// One harness started from another's shell inherits its markers, and acting as
/// the outer session would read its messages. So where several match, the
/// nearest of their processes above this one decides. Where that cannot be
/// seen, as in a sandbox that lets no `ps` run, neither is guessed at.
pub fn detect_harness() -> Result<Option<&'static HarnessMarker>, Undecided> {
    let marked: Vec<_> = HARNESSES
        .iter()
        .filter(|harness| env_value(harness.env).is_some())
        .collect();
    match marked[..] {
        [] => Ok(None),
        [only] => Ok(Some(only)),
        _ => match nearest(&marked, ancestors(), env_value) {
            Some(harness) => Ok(Some(harness)),
            None => Err(Undecided),
        },
    }
}

/// Which of `marked` is the first met going up through `ancestors`. None of
/// them, when one could be passed on the way without being known: it has no
/// process name to go by, and published no pid.
fn nearest(
    marked: &[&'static HarnessMarker],
    mut ancestors: impl Iterator<Item = Process>,
    lookup: impl Fn(&str) -> Option<String>,
) -> Option<&'static HarnessMarker> {
    let can_be_known = |harness: &&HarnessMarker| {
        harness.process.is_some() || harness.pid_env.and_then(&lookup).is_some()
    };
    if !marked.iter().all(can_be_known) {
        return None;
    }
    ancestors.find_map(|process| {
        marked.iter().copied().find(|harness| {
            let published = harness.pid_env.and_then(&lookup);
            harness.process.is_some_and(|name| process.is(name))
                || published.is_some_and(|pid| pid == process.pid.to_string())
        })
    })
}

/// One of the processes above this one.
pub struct Process {
    pub pid: u32,
    /// As `ps` has it: the whole path on macOS, and the bare name on Linux.
    pub command: String,
}

impl Process {
    fn is(&self, name: &str) -> bool {
        Path::new(&self.command).file_name() == Some(name.as_ref())
    }
}

/// How far up [`ancestors`] goes. A harness is a few shells above its command.
const MOST_ANCESTORS: usize = 16;

/// The processes above this one, nearest first, for as far as `ps` can say.
fn ancestors() -> impl Iterator<Item = Process> {
    let mut next = parent_pid();
    std::iter::from_fn(move || {
        let pid = next.filter(|pid| *pid > 1)?;
        let output = Command::new("ps")
            .args(["-o", "ppid=,comm=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let said = String::from_utf8_lossy(&output.stdout);
        let (parent, command) = said.trim().split_once(char::is_whitespace)?;
        next = parent.parse().ok();
        let command = command.trim().to_string();
        Some(Process { pid, command })
    })
    .take(MOST_ANCESTORS)
}

/// The process that started this one.
pub fn started_by() -> Option<Process> {
    ancestors().next()
}

/// The harness's own process, found by its name, for one that has a name to
/// find it by.
pub fn harness_process(harness: &str) -> Option<Process> {
    let name = harness_marker(harness)?.process?;
    ancestors().find(|process| process.is(name))
}

/// The detection itself, over any environment, so it can be tested without
/// touching this process's own.
pub fn detect_harness_in(
    lookup: impl Fn(&str) -> Option<String>,
) -> Option<&'static HarnessMarker> {
    HARNESSES
        .iter()
        .find(|harness| lookup(harness.env).is_some())
}

/// A recognised harness by id, so `--harness claude` still knows where the
/// session id and the pid live.
pub fn harness_marker(id: &str) -> Option<&'static HarnessMarker> {
    HARNESSES.iter().find(|harness| harness.id == id)
}

/// The id of the harness session in progress, when the harness publishes one.
pub fn session_id(harness: &str) -> Option<String> {
    session_id_in(harness, env_value)
}

/// The session lookup over any environment, for tests.
pub fn session_id_in(harness: &str, lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    harness_marker(harness)
        .and_then(|marker| marker.session_env)
        .and_then(lookup)
}

/// The process whose life is this participant's presence: the harness itself
/// when it publishes its pid, and the process that started this command when
/// it does not.
///
/// Codex publishes none, so its process is looked for by name. That is its
/// background server where one is running, which outlives the sessions in it:
/// a finished session then looks live until that server ends, and the next one
/// under its name is granted another rather than resuming it. The mistake the
/// other way is two sessions that are one participant.
///
/// The fallback is weak on purpose. It is better than nothing for a harness
/// this build does not know, and a join under it resumes rather than
/// multiplying identities when it is wrong.
pub fn pid(harness: &str) -> Option<u32> {
    pid_in(harness, env_value)
}

/// The pid lookup over any environment, for tests.
pub fn pid_in(harness: &str, lookup: impl Fn(&str) -> Option<String>) -> Option<u32> {
    harness_marker(harness)
        .and_then(|marker| marker.pid_env)
        .and_then(&lookup)
        .and_then(|raw| raw.parse::<u32>().ok())
        .filter(|pid| *pid > 0)
        .or_else(|| Some(harness_process(harness)?.pid))
        .or_else(parent_pid)
}

/// The process that started this command.
fn parent_pid() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(std::os::unix::process::parent_id())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// When a running process started, as the system reports it.
///
/// A pid on its own is not an identity: pids are reused, so a finished session
/// can be impersonated by whatever the kernel handed the number to next. The
/// start time pins it. `ps` is asked because it is everywhere and costs no
/// dependency; if it will not answer, the caller reads that as "not running",
/// which resumes rather than multiplies.
pub fn process_start(pid: u32) -> Option<String> {
    ask_ps("ps", pid).ok().flatten()
}

/// Whether the process that started when this says has gone, for a caller that
/// asks again and again and must not act on one bad answer: a `ps` that could
/// not be run, or did not finish, has not said that anything has gone.
pub fn has_gone(pid: u32, started_at: &str) -> bool {
    ask_ps("ps", pid).is_ok_and(|current| current.as_deref() != Some(started_at))
}

/// What `ps` says of a pid: when it started, nothing when there is no such
/// process, or an error when it did not get as far as answering.
fn ask_ps(ps: &str, pid: u32) -> std::io::Result<Option<String>> {
    let output = Command::new(ps)
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    match output.status.code() {
        Some(0) => {}
        Some(1) => return Ok(None),
        _ => return Err(std::io::Error::other(format!("ps: {}", output.status))),
    }
    // `lstart` is padded for a column; the value is the words, not the spaces.
    let started = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Ok(Some(started).filter(|started| !started.is_empty()))
}

/// Whether the process recorded at join time is the one running now: the pid
/// is alive and it started when the record says it did. An unrecorded start
/// time is not proof of anything, so it is not live.
pub fn still_running(pid: u32, started_at: Option<&str>) -> bool {
    match (started_at, process_start(pid)) {
        (Some(recorded), Some(current)) => recorded == current,
        _ => false,
    }
}

/// A set, non-empty environment variable. Empty is the same as unset: an
/// exported-but-blank marker means nothing.
fn env_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// This host's own short hostname, lowercased, reduced to the characters an
/// identity may hold and cut to `max` characters.
pub fn host(max: usize) -> String {
    let raw = hostname_command()
        .or_else(|| env_value("HOSTNAME"))
        .unwrap_or_default();
    short_host(&raw, max)
}

fn hostname_command() -> Option<String> {
    let output = Command::new("hostname")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// The short host: everything before the first dot, lowercased, with anything
/// an identity cannot hold folded to a hyphen, cut to `max`. A host that is
/// too long is cut rather than refused: it is not something the caller can
/// fix, and it must not stand between an agent and a channel.
pub fn short_host(raw: &str, max: usize) -> String {
    let short = raw.split('.').next().unwrap_or_default();
    let cleaned = cut(sanitize(short), max);
    if cleaned.is_empty() {
        UNKNOWN_HOST.to_string()
    } else {
        cleaned
    }
}

/// The project this command was run in: the basename of the repository when it
/// was run in one, and the basename of the working directory when it was not.
///
/// The repository is found through git's *common* directory, so every worktree
/// of one repository answers with the repository's own name. The name says
/// which project is talking; where that project is checked out is a placement
/// detail, and two live checkouts on one host is what suffixing is for.
pub fn project_basename() -> String {
    if let Some(common) = git_common_dir() {
        if let Some(name) = project_name(&common) {
            return name;
        }
    }
    if let Some(toplevel) = git(&["rev-parse", "--show-toplevel"]) {
        if let Some(name) = basename(Path::new(&toplevel)) {
            return name.to_string();
        }
    }
    std::env::current_dir()
        .ok()
        .and_then(|cwd| basename(&cwd).map(str::to_string))
        .unwrap_or_default()
}

/// The project a git common directory belongs to. `/w/madari/.git` and every
/// worktree of it answer `madari`, and so does a bare `/w/madari.git`.
pub fn project_name(common_dir: &Path) -> Option<String> {
    let name = common_dir.file_name()?.to_str()?;
    if name == ".git" {
        return common_dir.parent().and_then(basename).map(str::to_string);
    }
    Some(name.strip_suffix(".git").unwrap_or(name).to_string())
}

/// Git's common directory: the one directory every worktree of a repository
/// shares.
fn git_common_dir() -> Option<PathBuf> {
    // git 2.31 and newer can be asked for an absolute path outright.
    if let Some(absolute) = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
        return Some(PathBuf::from(absolute));
    }
    // Older git answers relative to the working directory.
    let path = PathBuf::from(git(&["rev-parse", "--git-common-dir"])?);
    if path.is_absolute() {
        return Some(path);
    }
    Some(std::env::current_dir().ok()?.join(path))
}

/// One line of git's answer, or `None` when git will not answer at all: not
/// installed, or not a repository.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let answer = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if answer.is_empty() {
        None
    } else {
        Some(answer)
    }
}

fn basename(path: &Path) -> Option<&str> {
    path.file_name().and_then(|name| name.to_str())
}

/// The derived name: the project basename, folded into the characters a name
/// may hold and cut to `max` characters.
///
/// The harness is not in it (ADR-0010). It is a field of the participant
/// already, and in the name it made two sessions of one repository differ by
/// a `-2` and nothing else. It is the fallback only when there is no project
/// to name, so that a name is never empty.
pub fn derived_name(project: &str, harness: &str, max: usize) -> String {
    let name = cut(sanitize(project), max);
    if name.is_empty() {
        cut(sanitize(harness), max)
    } else {
        name
    }
}

/// The hour and minute in a process start time as `ps -o lstart=` gives it
/// (`Wed Sep 23 11:48:53 2026`), as `1148`, and the same with the seconds as
/// `114853`. These are what a second live session under one name is told
/// apart by: not random, and something a person can match against the
/// terminal the session started in. `None` when there is no clock time in it.
pub fn start_clock(started_at: &str) -> Option<(String, String)> {
    started_at.split_whitespace().find_map(|word| {
        let parts: Vec<&str> = word.split(':').collect();
        let [hours, minutes, seconds] = parts.as_slice() else {
            return None;
        };
        let two = |part: &str| part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit());
        if !(two(hours) && two(minutes) && two(seconds)) {
            return None;
        }
        Some((
            format!("{hours}{minutes}"),
            format!("{hours}{minutes}{seconds}"),
        ))
    })
}

/// A value cut to `max` characters without leaving a hyphen dangling at the
/// cut.
fn cut(value: String, max: usize) -> String {
    if value.chars().count() <= max {
        return value;
    }
    let cut: String = value.chars().take(max).collect();
    cut.trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(
        pairs: &'static [(&'static str, &'static str)],
    ) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_ps_that_did_not_answer_does_not_say_a_process_has_gone() {
        let mut child = Command::new("sleep").arg("60").spawn().expect("a process");
        let pid = child.id();
        let started = process_start(pid).expect("it is running");
        assert!(!has_gone(pid, &started));
        assert!(has_gone(pid, "some other time"));
        child.kill().expect("kill");
        child.wait().expect("reap");
        assert!(has_gone(pid, &started));

        assert!(ask_ps("/nowhere/ps", pid).is_err());
    }

    #[test]
    fn claude_code_is_recognised_by_its_marker() {
        let marker = detect_harness_in(environment(&[("CLAUDECODE", "1")])).expect("claude");
        assert_eq!(marker.id, "claude");
        assert_eq!(marker.session_env, Some("CLAUDE_CODE_SESSION_ID"));
        assert_eq!(marker.pid_env, Some("CLAUDE_PID"));
    }

    #[test]
    fn codex_is_recognised_by_its_thread_and_found_by_its_session() {
        let env = environment(&[
            ("CODEX_THREAD_ID", "a-subagent"),
            ("CODEX_SESSION_ID", "its-parent"),
        ]);
        assert_eq!(detect_harness_in(&env).expect("codex").id, "codex");
        assert_eq!(session_id_in("codex", &env).as_deref(), Some("its-parent"));
        // One from before it published a session is Codex, and has none.
        let old = environment(&[("CODEX_THREAD_ID", "a-thread")]);
        assert_eq!(detect_harness_in(&old).expect("codex").id, "codex");
        assert_eq!(session_id_in("codex", &old), None);
        // `CODEX_HOME` alone is a person's shell with a setting in it.
        assert!(detect_harness_in(environment(&[("CODEX_HOME", "/x")])).is_none());
    }

    #[test]
    fn a_harness_inside_another_is_the_nearer_of_the_two() {
        let both: Vec<_> = HARNESSES.iter().collect();
        let env = environment(&[("CLAUDE_PID", "40")]);
        let above = |processes: &[(u32, &str)]| {
            let processes: Vec<Process> = processes
                .iter()
                .map(|(pid, command)| Process {
                    pid: *pid,
                    command: (*command).to_string(),
                })
                .collect();
            nearest(&both, processes.into_iter(), &env).map(|harness| harness.id)
        };
        let codex = "/opt/codex/bin/codex";
        assert_eq!(
            above(&[(60, "bash"), (50, codex), (40, "claude")]),
            Some("codex")
        );
        assert_eq!(
            above(&[(60, "bash"), (40, "claude"), (30, codex)]),
            Some("claude")
        );
        // Codex's background server keeps the environment it was started from.
        assert_eq!(above(&[(60, "bash"), (50, "codex")]), Some("codex"));
        assert_eq!(above(&[(60, "/x/codex-notes"), (50, "zsh")]), None);
        assert_eq!(above(&[]), None, "no `ps` to ask");

        // A Claude Code that publishes no pid would be walked past unseen.
        let outer = Process {
            pid: 30,
            command: codex.to_string(),
        };
        let found = nearest(&both, std::iter::once(outer), environment(&[]));
        assert!(found.is_none());
    }

    #[test]
    fn an_unmarked_environment_matches_nothing() {
        assert!(detect_harness_in(environment(&[("SHELL", "/bin/bash")])).is_none());
        assert!(detect_harness_in(environment(&[])).is_none());
    }

    #[test]
    fn a_session_id_is_read_from_the_harness_that_publishes_one() {
        let env = environment(&[("CLAUDE_CODE_SESSION_ID", "abc-123")]);
        assert_eq!(session_id_in("claude", &env).as_deref(), Some("abc-123"));
        // An unrecognised harness has nowhere to read a session id from.
        assert_eq!(session_id_in(UNKNOWN_HARNESS, &env), None);
    }

    #[test]
    fn the_recorded_pid_is_the_harness_and_not_the_parent() {
        let parent = parent_pid().expect("a parent on unix");

        // The harness publishes its own pid, and that is the one recorded.
        let env = environment(&[("CLAUDE_PID", "4242")]);
        assert_eq!(pid_in("claude", &env), Some(4242));

        // Nothing published: fall back to the process that started this one.
        assert_eq!(pid_in("claude", environment(&[])), Some(parent));
        assert_eq!(pid_in(UNKNOWN_HARNESS, &env), Some(parent));

        // Nonsense, and a pid nothing can be: the fallback, not a bad number.
        assert_eq!(
            pid_in("claude", environment(&[("CLAUDE_PID", "not-a-pid")])),
            Some(parent)
        );
        assert_eq!(
            pid_in("claude", environment(&[("CLAUDE_PID", "0")])),
            Some(parent)
        );
    }

    #[test]
    fn a_process_is_running_only_when_it_started_when_the_record_says() {
        let mine = std::process::id();
        let started = process_start(mine).expect("this process is running");

        assert!(still_running(mine, Some(&started)));
        // The pid is alive, but it is not the process that was recorded: this
        // is what pid reuse looks like.
        assert!(!still_running(mine, Some("Thu Jan  1 00:00:00 2015")));
        // Nothing recorded is not evidence of anything.
        assert!(!still_running(mine, None));
        // A pid that cannot exist.
        assert!(!still_running(u32::MAX, Some(&started)));
        assert_eq!(process_start(u32::MAX), None);
    }

    #[test]
    fn a_host_is_short_and_lowercase() {
        assert_eq!(short_host("MacBookPro.local", 64), "macbookpro");
        assert_eq!(short_host("quadhost", 64), "quadhost");
        assert_eq!(short_host("build_box.example.com", 64), "build-box");
        assert_eq!(short_host("", 64), UNKNOWN_HOST);
        assert_eq!(short_host("...", 64), UNKNOWN_HOST);
    }

    #[test]
    fn a_host_too_long_for_an_identity_is_cut_rather_than_refused() {
        let host = short_host(&"h".repeat(200), 64);
        assert_eq!(host.chars().count(), 64);
        crate::store::validate_host(&host).expect("a cut host is still a host");
    }

    #[test]
    fn a_project_is_the_repository_every_worktree_shares() {
        let name = |path: &str| project_name(Path::new(path));
        assert_eq!(name("/w/madari/.git").as_deref(), Some("madari"));
        // A worktree's common directory is the main repository's own.
        assert_eq!(name("/w/madari/.git/").as_deref(), Some("madari"));
        // A bare repository has no `.git` directory to sit inside.
        assert_eq!(name("/w/madari.git").as_deref(), Some("madari"));
        assert_eq!(name("/w/madari").as_deref(), Some("madari"));
        assert_eq!(name("/"), None);
    }

    #[test]
    fn a_derived_name_is_the_project_and_not_the_harness() {
        assert_eq!(derived_name("notes-method", "claude", 64), "notes-method");
        assert_eq!(derived_name("saneha", UNKNOWN_HARNESS, 64), "saneha");
        assert_eq!(derived_name("My_Repo", "claude", 64), "my-repo");
        // With no project to name, the harness is better than nothing.
        assert_eq!(derived_name("", "claude", 64), "claude");
    }

    #[test]
    fn a_start_time_gives_its_clock() {
        assert_eq!(
            start_clock("Wed Sep 23 11:48:53 2026"),
            Some(("1148".to_string(), "114853".to_string()))
        );
        // `ps` pads a single-digit day with a second space.
        assert_eq!(
            start_clock("Thu Jan  1 00:00:00 2015"),
            Some(("0000".to_string(), "000000".to_string()))
        );
        assert_eq!(start_clock("not a time"), None);
        assert_eq!(start_clock("1:2:3"), None);
        assert_eq!(start_clock(""), None);
    }

    #[test]
    fn a_derived_name_is_cut_to_the_cap_without_a_trailing_hyphen() {
        let long = "a".repeat(200);
        let name = derived_name(&long, "claude", 64);
        assert_eq!(name.chars().count(), 64);
        assert!(!name.ends_with('-'), "{name}");

        // The cut lands exactly on a hyphen, which must not be left dangling.
        assert_eq!(derived_name("bbbbbbbbb-c", "claude", 10), "bbbbbbbbb");
    }
}
