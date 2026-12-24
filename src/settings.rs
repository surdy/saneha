//! The file a harness keeps its hooks in, and the entries `saneha init --hooks`
//! puts in it and `saneha init --no-hooks` takes out: Claude Code's
//! `settings.json` (ADR-0013), and Codex's `hooks.json` (ADR-0015), which holds
//! the same shape.
//!
//! The file is the person's. It holds their permissions and other tools'
//! hooks, so everything this does not understand is a reason to stop and say
//! so, and everything it does not own is written back as it was found.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Map, Value};

use crate::hook::Harness;
use crate::skill::Action;

/// How long a harness lets a held wait run, in seconds. Claude Code enforces
/// `timeout` on an `asyncRewake` hook and discards the output of one it
/// cancels, and the next is started only when another turn ends, so this is
/// also how long an idle session stays reachable: a day.
pub const WAIT_TIMEOUT: u64 = 24 * 60 * 60;

/// How long it lets a check run. The check bounds itself well under this;
/// this is for whatever that did not think of.
const CHECK_TIMEOUT: u64 = 10;

/// The hooks: the event, and the `saneha hook` verb it runs.
fn hooks_of(harness: Harness) -> &'static [(&'static str, &'static str)] {
    match harness {
        // A tool call that failed is its own event, and a red test loop is made
        // of them.
        Harness::Claude => &[
            ("PostToolUse", "check"),
            ("PostToolUseFailure", "check"),
            ("Stop", "wait"),
        ],
        // Here it is not. The first is how `wait` knows that a turn began.
        Harness::Codex => &[
            ("UserPromptSubmit", "check"),
            ("PostToolUse", "check"),
            ("Stop", "wait"),
        ],
    }
}

/// What happened to the settings file.
#[derive(Debug, serde::Serialize)]
pub struct Installed {
    pub path: PathBuf,
    pub action: Action,
    /// The binary the hooks run. Absent when they were taken out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// Where the harness keeps its user's hooks: under `CLAUDE_CONFIG_DIR` or
/// `CODEX_HOME` when that is set, as the harness itself reads it, else in its
/// directory in the home.
pub fn path(harness: Harness, home: &Path) -> PathBuf {
    let (variable, directory, file) = match harness {
        Harness::Claude => ("CLAUDE_CONFIG_DIR", ".claude", "settings.json"),
        Harness::Codex => ("CODEX_HOME", ".codex", "hooks.json"),
    };
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(directory))
        .join(file)
}

/// Whether a binary sits in a Cargo build directory, where the next build of
/// any branch replaces it.
pub fn is_a_build(binary: &Path) -> bool {
    binary.components().any(|part| part.as_os_str() == "target")
}

/// Puts the hooks into the settings file at `path`, running `command`.
///
/// Refuses, writing nothing, when the harness has no directory here or the
/// file is not one this can add to without guessing.
pub fn install(harness: Harness, path: &Path, command: &str, dry_run: bool) -> Result<Installed> {
    let shown = path.display();
    if !path.parent().is_some_and(Path::is_dir) {
        let name = match harness {
            Harness::Claude => "Claude Code",
            Harness::Codex => "Codex",
        };
        return Err(anyhow!(
            "there is no {name} directory to hold {shown}, so no hooks were installed"
        ));
    }
    let before = read(path)?;
    let mut settings = before.clone().unwrap_or_else(|| json!({}));
    let changed = merge(harness, &mut settings, command)
        .with_context(|| format!("{shown} was left alone"))?;

    let action = match (changed, &before) {
        (false, _) => Action::UpToDate,
        (true, None) => Action::Installed,
        (true, Some(_)) => Action::Updated,
    };
    if changed {
        may_be_written(path)?;
        if !dry_run {
            save(path, &settings)?;
        }
    }
    Ok(Installed {
        path: path.to_path_buf(),
        action,
        command: Some(command.to_string()),
    })
}

/// Takes saneha's hooks out of the settings file at `path`, and nothing else.
///
/// A file with none of them, or no file, is already as asked. One this cannot
/// read is refused under the same rules as [`install`], because "removed" said
/// of a file that still runs the hooks would be worse than a refusal.
pub fn remove(harness: Harness, path: &Path, dry_run: bool) -> Result<Installed> {
    let shown = path.display();
    let mut settings = read(path)?.unwrap_or_else(|| json!({}));
    let changed =
        strip(harness, &mut settings).with_context(|| format!("{shown} was left alone"))?;
    if changed {
        may_be_written(path)?;
        if !dry_run {
            save(path, &settings)?;
        }
    }
    Ok(Installed {
        path: path.to_path_buf(),
        action: if changed {
            Action::Removed
        } else {
            Action::UpToDate
        },
        command: None,
    })
}

/// What the file holds, or `None` when there is no file. An empty one holds an
/// empty object, since there is nothing in it to lose.
fn read(path: &Path) -> Result<Option<Value>> {
    let shown = path.display();
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(anyhow::Error::new(err).context(format!("could not read {shown}"))),
    };
    if raw.trim().is_empty() {
        return Ok(Some(json!({})));
    }
    serde_json::from_str(&raw)
        .map(Some)
        .with_context(|| format!("{shown} is not valid JSON, so it was left alone"))
}

/// Refuses a link to nothing and a read-only file. A rename would get past
/// both, and each is somebody saying that this file is kept from somewhere else
/// or is not to be changed.
fn may_be_written(path: &Path) -> Result<()> {
    let shown = path.display();
    if path.is_symlink() && !path.exists() {
        return Err(anyhow!(
            "{shown} is a link to a file that is not there, so it was left alone"
        ));
    }
    if std::fs::metadata(path).is_ok_and(|file| file.permissions().readonly()) {
        return Err(anyhow!("{shown} is read-only, so it was left alone"));
    }
    Ok(())
}

fn save(path: &Path, settings: &Value) -> Result<()> {
    write(
        path,
        &format!("{}\n", serde_json::to_string_pretty(settings)?),
    )
    .with_context(|| format!("could not write {}", path.display()))
}

/// Removes every handler that is saneha's, whatever event it is under, and
/// answers whether there was one.
///
/// A group this empties goes too, unless it says something besides its
/// handlers, and then so does the event list, if that group was all of it. Two
/// lists stay: one with nothing taken out of it, and one whose group carries
/// the [`FOUND_EMPTY`] mark, which was an empty list before saneha.
fn strip(harness: Harness, settings: &mut Value) -> Result<bool> {
    let settings = settings
        .as_object_mut()
        .ok_or_else(|| anyhow!("it does not hold a JSON object"))?;
    let Some(hooks) = settings.get_mut("hooks") else {
        return Ok(false);
    };
    let hooks = hooks
        .as_object_mut()
        .ok_or_else(|| anyhow!("its \"hooks\" is not an object"))?;

    let ours = |handler: &Value| {
        ["check", "wait"]
            .iter()
            .any(|verb| recognised(harness, handler, verb).is_some())
    };
    let mut changed = false;
    let mut emptied = Vec::new();
    let mark = json!(FOUND_EMPTY);
    for (event, groups) in hooks.iter_mut() {
        let groups = groups
            .as_array_mut()
            .ok_or_else(|| anyhow!("its \"hooks\" has a {event} that is not a list"))?;
        let before = groups.len();
        let mut found_empty = false;
        groups.retain_mut(|group| {
            let marked = group.get("matcher") == Some(&mark);
            let says = if marked { 2 } else { 1 };
            let alone = group.as_object().is_some_and(|group| group.len() == says);
            let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let had = handlers.len();
            handlers.retain(|handler| !ours(handler));
            let took = handlers.len() < had;
            changed |= took;
            let gone = took && alone && handlers.is_empty();
            found_empty |= gone && marked;
            !gone
        });
        if groups.is_empty() && before > 0 && !found_empty {
            emptied.push(event.clone());
        }
    }
    for event in &emptied {
        hooks.shift_remove(event);
    }
    if hooks.is_empty() && !emptied.is_empty() {
        settings.shift_remove("hooks");
    }
    Ok(changed)
}

/// The matcher put on a group that goes into an event list that was there and
/// empty, so that [`strip`] can put the empty list back. The file is all that
/// an install and a removal share, so the mark has to be in it, and this one
/// means nothing to either harness: Claude Code documents an empty matcher to
/// match what an absent one does, and to be ignored by the events that take
/// none, and Codex's source does the same.
const FOUND_EMPTY: &str = "";

/// Adds what is missing, and answers whether anything was.
fn merge(harness: Harness, settings: &mut Value, command: &str) -> Result<bool> {
    let before = settings.clone();
    let hooks = settings
        .as_object_mut()
        .ok_or_else(|| anyhow!("it does not hold a JSON object"))?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("its \"hooks\" is not an object"))?;

    for (event, verb) in hooks_of(harness) {
        let found_empty = hooks.get(*event) == Some(&json!([]));
        let groups = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| anyhow!("its \"hooks\" has a {event} that is not a list"))?;
        let ours = groups
            .iter_mut()
            .filter_map(|group| group.get_mut("hooks")?.as_array_mut())
            .flatten()
            .find_map(|handler| Some((recognised(harness, handler, verb)?, handler)));
        match ours {
            // Written by hand as one shell string, and doing the job already.
            Some((Form::ByHand, _)) => {}
            // Ours, from a binary that may since have moved or from before the
            // guard. A timeout that is there is kept, being the one number a
            // person might have tuned.
            Some((Form::Written, handler)) => {
                if let Some(handler) = handler.as_object_mut() {
                    handler.shift_remove("args");
                }
                for (key, value) in handler_for(harness, verb, command) {
                    if key != "timeout" || handler.get("timeout").is_none() {
                        handler[&key] = value;
                    }
                }
            }
            None if found_empty => groups.push(
                json!({"matcher": FOUND_EMPTY, "hooks": [handler_for(harness, verb, command)]}),
            ),
            None => groups.push(json!({"hooks": [handler_for(harness, verb, command)]})),
        }
    }
    Ok(*settings != before)
}

/// The entry for one verb.
///
/// It goes through a shell for one reason: a binary without this verb, which is
/// any older one, exits 2 on it, and 2 is the code that wakes. So the binary is
/// asked first whether it has the verb, and one that has not, or is not there,
/// is exit 0 and silence. The shell ends in `exec`, so the harness itself is
/// the parent, which is how a held wait knows when to end.
///
/// It is one string, with no `args`. Claude Code before 2.1.139 ignores that
/// key, and an entry of `/bin/sh` with its script in `args` was then a bare
/// shell, which read the hook's JSON, tool output and all, as commands. The
/// string goes to a shell that may be the person's own, so the path is quoted
/// in the one way all of them read.
fn handler_for(harness: Harness, verb: &str, binary: &str) -> Map<String, Value> {
    let mut handler = Map::new();
    handler.insert("type".to_string(), json!("command"));
    let binary = binary.replace('\'', r"'\''");
    let command = format!("{}'{binary}'", before_the_binary(harness, verb));
    handler.insert("command".to_string(), json!(command));
    let held = match harness {
        Harness::Claude => "asyncRewake",
        Harness::Codex => "async",
    };
    if verb == "wait" {
        handler.insert(held.to_string(), json!(true));
        handler.insert("timeout".to_string(), json!(WAIT_TIMEOUT));
    } else {
        handler.insert("timeout".to_string(), json!(CHECK_TIMEOUT));
    }
    handler
}

/// The script 0.7.0 and 0.8.0 wrote for Claude Code, in `args`. It is kept so
/// that [`recognised`] knows those entries, and `init` upgrades or removes them.
fn guarded(verb: &str) -> String {
    format!(
        "\"$0\" hook {verb} --help </dev/null >/dev/null 2>&1 || exit 0; exec \"$0\" hook {verb}"
    )
}

/// An installed entry up to the binary, which is the last word of it. The outer
/// shell ends in `exec` for the reason the script does. [`recognised`] knows an
/// entry by being exactly this, so when it is reworded after a release, the
/// released wording has to be kept there too.
fn before_the_binary(harness: Harness, verb: &str) -> String {
    let named = match harness {
        Harness::Claude => "",
        Harness::Codex => " --harness codex",
    };
    format!(
        "exec /bin/sh -c '\"$0\" hook {verb} --help </dev/null >/dev/null 2>&1 || exit 0; \
         exec \"$0\" hook {verb}{named}' "
    )
}

enum Form {
    /// One `init --hooks` wrote, now or before the guard.
    Written,
    /// One a person wrote, as a shell string.
    ByHand,
}

/// Whether a handler runs `saneha hook <verb>` and nothing else, and who wrote
/// it. Anything that does more than that, or that runs something merely named
/// like it, is somebody's own: it is not this module's to edit or to remove.
fn recognised(harness: Harness, handler: &Value, verb: &str) -> Option<Form> {
    let command = handler.get("command")?.as_str()?;
    if let Some(binary) = command.strip_prefix(&before_the_binary(harness, verb)) {
        return (plain_words(binary)?.len() == 1).then_some(Form::Written);
    }
    let Some(args) = handler.get("args") else {
        let words = plain_words(command)?;
        let run = words.iter().position(|word| !word.assigns)?;
        let (binary, given) = words[run..].split_first()?;
        let given: Vec<&str> = given.iter().map(|word| word.text.as_str()).collect();
        // Without the flag it is Claude Code's hook, and under Codex wakes
        // nobody, so it is not doing this one's job.
        let asked = match harness {
            Harness::Claude => given == ["hook", verb],
            Harness::Codex => given == ["hook", verb, "--harness", "codex"],
        };
        let ours = is_saneha(&binary.text) && asked;
        return ours.then_some(Form::ByHand);
    };
    let args: Vec<&str> = args
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    let ours = match args.as_slice() {
        ["hook", given] => is_saneha(command) && *given == verb,
        // Nobody else writes that script, so it is ours whatever the binary it
        // was given is called, `saneha-dev` say.
        ["-c", script, _] => command == "/bin/sh" && *script == guarded(verb),
        _ => false,
    };
    ours.then_some(Form::Written)
}

/// By the whole file name: `saneha.sh` is a script around it, not it.
fn is_saneha(path: &str) -> bool {
    Path::new(path).file_name() == Some("saneha".as_ref())
}

/// One word of a shell string, without its quotes.
#[derive(Default)]
struct Word {
    text: String,
    /// Whether it is `NAME=value`, were it to come before the command. To a
    /// shell it is not when any of `NAME=` is quoted.
    assigns: bool,
    /// Whether a quote or a backslash came before any `=`.
    quoted: bool,
}

impl Word {
    fn quote(&mut self) {
        self.quoted |= !self.assigns;
    }

    fn push(&mut self, c: char) {
        self.assigns |= c == '=' && !self.quoted && is_a_name(&self.text);
        self.text.push(c);
    }
}

fn is_a_name(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The words of a shell string that is one simple command, unquoted but not
/// expanded, or `None` when it is more than that: a second command, a
/// redirection, a substitution, or a quote left open.
fn plain_words(line: &str) -> Option<Vec<Word>> {
    let mut words = Vec::new();
    let mut word: Option<Word> = None;
    let mut quote = None;
    let mut chars = line.trim_matches([' ', '\t', '\n']).chars().peekable();
    while let Some(c) = chars.next() {
        let substitutes = c == '`' || (c == '$' && chars.peek() == Some(&'('));
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some('\''), _) => word.get_or_insert_default().push(c),
            _ if substitutes => return None,
            (Some(_), '\\') if !matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                word.get_or_insert_default().push(c);
            }
            (_, '\\') => {
                let word = word.get_or_insert_default();
                word.quote();
                word.push(chars.next()?);
            }
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default().quote();
            }
            (None, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '\n') => return None,
            // Blanks as the shell has them, and not every space Unicode has.
            (None, ' ' | '\t') => words.extend(word.take()),
            (None, _) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// Writes beside the file and renames onto it, so a crash leaves the old
/// settings or the new ones. A link is followed first — a settings file kept
/// in a dotfiles repository stays there — and the mode is carried over.
fn write(path: &Path, body: &str) -> std::io::Result<()> {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(".saneha.tmp");
    let temporary = PathBuf::from(temporary);
    let written = std::fs::write(&temporary, body)
        .and_then(|()| match std::fs::metadata(&path) {
            Ok(there) => std::fs::set_permissions(&temporary, there.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| std::fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const BINARY: &str = "/opt/bin/saneha";

    fn directory() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("settings.json");
        (directory, path)
    }

    fn read(path: &Path) -> Value {
        super::read(path).expect("JSON").expect("the settings")
    }

    #[test]
    fn a_fresh_install_writes_them_and_a_second_changes_nothing() {
        let (_directory, path) = directory();
        let first = install(Harness::Claude, &path, BINARY, false).expect("install");
        assert_eq!(first.action, Action::Installed);
        let script = |verb: &str| {
            format!(
                "exec /bin/sh -c '\"$0\" hook {verb} --help </dev/null >/dev/null 2>&1 || exit 0; \
                 exec \"$0\" hook {verb}' '{BINARY}'"
            )
        };
        let check = json!([{"hooks": [{
            "type": "command", "command": script("check"), "timeout": 10
        }]}]);
        assert_eq!(
            read(&path),
            json!({"hooks": {
                "PostToolUse": check,
                "PostToolUseFailure": check,
                "Stop": [{"hooks": [{
                    "type": "command", "command": script("wait"),
                    "asyncRewake": true, "timeout": 86400
                }]}]
            }})
        );

        let bytes = std::fs::read(&path).expect("the settings");
        let second = install(Harness::Claude, &path, BINARY, false).expect("install again");
        assert_eq!(second.action, Action::UpToDate);
        assert_eq!(std::fs::read(&path).expect("the settings"), bytes);
    }

    #[test]
    fn what_was_there_stays_where_it_was() {
        let (_directory, path) = directory();
        let theirs = r#"{
  "zebra": 1,
  "permissions": {"allow": ["Bash(ls *)"]},
  "hooks": {
    "Stop": [{"hooks": [{"type": "command", "command": "say done"}]}],
    "PreToolUse": [{"matcher": "Bash", "hooks": []}]
  },
  "alpha": 2
}"#;
        std::fs::write(&path, theirs).expect("seed");
        install(Harness::Claude, &path, BINARY, false).expect("install");

        let after = read(&path);
        let before: Value = serde_json::from_str(theirs).expect("JSON");
        assert_eq!(after["hooks"]["Stop"][0], before["hooks"]["Stop"][0]);
        assert_eq!(after["hooks"]["Stop"].as_array().map(Vec::len), Some(2));
        assert_eq!(after["hooks"]["PreToolUse"], before["hooks"]["PreToolUse"]);
        assert_eq!(after["permissions"], before["permissions"]);
        // In the order it was written, or the person's next diff is noise.
        let keys: Vec<&String> = after.as_object().expect("object").keys().collect();
        assert_eq!(keys, ["zebra", "permissions", "hooks", "alpha"]);
    }

    #[test]
    fn a_binary_that_moved_is_followed_and_a_tuned_timeout_is_kept() {
        let (_directory, path) = directory();
        install(Harness::Claude, &path, "/old/saneha", false).expect("install");
        let mut settings = read(&path);
        settings["hooks"]["Stop"][0]["hooks"][0]["timeout"] = json!(7200);
        std::fs::write(&path, settings.to_string()).expect("tune");

        let again = install(Harness::Claude, &path, BINARY, false).expect("install again");
        assert_eq!(again.action, Action::Updated);
        let after = read(&path);
        let stop = &after["hooks"]["Stop"];
        assert_eq!(stop.as_array().map(Vec::len), Some(1));
        let command = stop[0]["hooks"][0]["command"].as_str().expect("command");
        assert!(command.ends_with("'/opt/bin/saneha'"), "{command}");
        assert_eq!(stop[0]["hooks"][0]["timeout"], 7200);
    }

    /// What the first version of `init --hooks` wrote: the binary run directly,
    /// two events, and nothing between an older binary and exit 2.
    fn unguarded() -> Value {
        json!({"hooks": {
            "PostToolUse": [{"hooks": [{
                "type": "command", "command": BINARY, "args": ["hook", "check"], "timeout": 10
            }]}],
            "Stop": [{"hooks": [{
                "type": "command", "command": BINARY, "args": ["hook", "wait"],
                "asyncRewake": true, "timeout": 86400
            }]}]
        }})
    }

    /// What 0.7.0 and 0.8.0 wrote, which a Claude Code before 2.1.139 takes for
    /// a shell with nothing to run but the hook's own input.
    fn in_args() -> Value {
        let group = |verb: &str| {
            json!([{"hooks": [{
                "type": "command", "command": "/bin/sh",
                "args": ["-c", guarded(verb), "/old/saneha"], "timeout": 10
            }]}])
        };
        let mut wait = group("wait");
        wait[0]["hooks"][0]["asyncRewake"] = json!(true);
        wait[0]["hooks"][0]["timeout"] = json!(86400);
        json!({"hooks": {
            "PostToolUse": group("check"), "PostToolUseFailure": group("check"), "Stop": wait
        }})
    }

    #[test]
    fn a_released_entry_becomes_the_one_a_fresh_install_writes() {
        for released in [unguarded(), in_args()] {
            let (_directory, path) = directory();
            std::fs::write(&path, released.to_string()).expect("seed");
            assert_eq!(
                install(Harness::Claude, &path, BINARY, false)
                    .expect("install")
                    .action,
                Action::Updated
            );
            let (_fresh_directory, fresh) = directory();
            install(Harness::Claude, &fresh, BINARY, false).expect("install");
            assert_eq!(read(&path), read(&fresh));

            std::fs::write(&path, released.to_string()).expect("seed");
            remove(Harness::Claude, &path, false).expect("remove");
            assert_eq!(read(&path), json!({}));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_file_and_a_link_to_nothing_are_left_alone() {
        use std::os::unix::fs::PermissionsExt;

        let (directory, path) = directory();
        std::fs::write(&path, "{}").expect("seed");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).expect("mode");
        install(Harness::Claude, &path, BINARY, true).expect_err("so says a dry run");
        let refused = install(Harness::Claude, &path, BINARY, false).expect_err("read-only");
        assert!(refused.to_string().contains("read-only"), "{refused}");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{}");

        let link = directory.path().join("link.json");
        std::os::unix::fs::symlink("nowhere.json", &link).expect("link");
        let refused = install(Harness::Claude, &link, BINARY, false).expect_err("dangling");
        assert!(refused.to_string().contains("not there"), "{refused}");
        assert!(link.is_symlink());
    }

    #[test]
    fn a_removal_takes_every_shape_of_ours_and_leaves_the_rest() {
        // Installed into somebody's file and taken out again, it is their file.
        let (_directory, path) = directory();
        let theirs = json!({
            "zebra": 1,
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": "say done"}]}],
                "PreToolUse": [],
                "PostToolUse": [{"matcher": "Bash", "hooks": []}]
            },
            "alpha": 2
        });
        std::fs::write(&path, theirs.to_string()).expect("seed");
        install(Harness::Claude, &path, BINARY, false).expect("install");
        let dry = remove(Harness::Claude, &path, true).expect("dry run");
        assert_eq!(dry.action, Action::Removed);
        assert!(read(&path)["hooks"]["PostToolUseFailure"].is_array());
        let gone = remove(Harness::Claude, &path, false).expect("remove");
        assert_eq!(gone.action, Action::Removed);
        assert_eq!(
            serde_json::to_string(&read(&path)).expect("JSON"),
            theirs.to_string()
        );
        let bytes = std::fs::read(&path).expect("the settings");
        assert_eq!(
            remove(Harness::Claude, &path, false).expect("again").action,
            Action::UpToDate
        );
        assert_eq!(std::fs::read(&path).expect("the settings"), bytes);

        // The first version's entries, and one written by hand.
        std::fs::write(&path, unguarded().to_string()).expect("seed");
        remove(Harness::Claude, &path, false).expect("remove");
        assert_eq!(read(&path), json!({}));
        let by_hand = json!({"hooks": {"PostToolBatch": [{"hooks": [
            {"type": "command", "command": "SANEHA_URL=http://x saneha hook check"},
            {"type": "command", "command": "tidy up; saneha hook check"}
        ]}]}});
        std::fs::write(&path, by_hand.to_string()).expect("seed");
        remove(Harness::Claude, &path, false).expect("remove");
        let kept = &read(&path)["hooks"]["PostToolBatch"][0]["hooks"];
        assert_eq!(kept.as_array().map(Vec::len), Some(1));
        assert_eq!(kept[0]["command"], "tidy up; saneha hook check");
    }

    /// Each of these was once taken for saneha's own, and removed or rewritten.
    #[test]
    fn what_only_looks_like_saneha_s_is_left_alone() {
        let export = "export SANEHA_URL=http://other; exec \"$0\" hook check";
        for theirs in [
            json!({"type": "command", "command": "echo saneha hook check"}),
            json!({"type": "command", "command": "/opt/pre-saneha hook check"}),
            json!({"type": "command", "command": "/usr/local/bin/saneha.sh",
                   "args": ["hook", "check"]}),
            json!({"type": "command", "command": "/bin/sh",
                   "args": ["-c", export, "/opt/x/saneha"]}),
            json!({"type": "command", "command": "/opt/bin/saneha.sh hook check"}),
            json!({"type": "command", "command": "saneha hook check > /tmp/log"}),
            json!({"type": "command", "command": "saneha hook check || true"}),
        ] {
            let (_directory, path) = directory();
            let before = json!({"hooks": {"PostToolUse": [{"hooks": [theirs]}]}});
            std::fs::write(&path, before.to_string()).expect("seed");
            assert_eq!(
                remove(Harness::Claude, &path, false)
                    .expect("remove")
                    .action,
                Action::UpToDate,
                "{theirs}"
            );
            assert_eq!(read(&path), before);

            // An install puts its own beside it, and takes only that out.
            install(Harness::Claude, &path, BINARY, false).expect("install");
            let groups = read(&path)["hooks"]["PostToolUse"].clone();
            assert_eq!(groups[0], before["hooks"]["PostToolUse"][0], "{theirs}");
            assert_eq!(groups.as_array().map(Vec::len), Some(2), "{theirs}");
            remove(Harness::Claude, &path, false).expect("remove");
            assert_eq!(read(&path), before);
        }
    }

    #[test]
    fn a_binary_by_another_name_is_installed_once_and_removed() {
        let (_directory, path) = directory();
        install(Harness::Claude, &path, "/opt/bin/saneha-dev", false).expect("install");
        let bytes = std::fs::read(&path).expect("the settings");
        assert_eq!(
            install(Harness::Claude, &path, "/opt/bin/saneha-dev", false)
                .expect("again")
                .action,
            Action::UpToDate
        );
        assert_eq!(std::fs::read(&path).expect("the settings"), bytes);
        remove(Harness::Claude, &path, false).expect("remove");
        assert_eq!(read(&path), json!({}));
    }

    #[test]
    fn a_shell_string_is_ours_only_as_one_plain_command() {
        let ours = |command: &str| {
            recognised(Harness::Claude, &json!({"command": command}), "check").is_some()
        };
        for command in [
            "saneha hook check",
            " A=1 _B='x; y' \"$HOME/my bin/saneha\"  hook 'check' ",
            "/a\\ b/saneha hook check",
        ] {
            assert!(ours(command), "{command}");
        }
        for command in [
            "",
            "A=1",
            "saneha hook",
            "saneha hook wait",
            "saneha hook check --bogus",
            "saneha --as x hook check",
            "1A=1 saneha hook check",
            "\"A=1\" saneha hook check",
            "A\\=1 saneha hook check",
            "saneha\u{a0}hook\u{a0}check",
            "\u{a0}saneha hook check",
            "'saneha hook check'",
            "\"$(evil)/saneha\" hook check",
            "A=`evil` saneha hook check",
            "tidy\nsaneha hook check",
            "'/a/saneha hook check",
        ] {
            assert!(!ours(command), "{command}");
        }
    }

    #[test]
    fn a_removal_leaves_the_empty_lists_an_install_found_and_no_others() {
        let (_directory, path) = directory();
        // `PostToolUse` is not there, so its list is saneha's and goes.
        let theirs = json!({"hooks": {"PostToolUseFailure": [], "Stop": [], "PreToolUse": []}});
        std::fs::write(&path, theirs.to_string()).expect("seed");
        install(Harness::Claude, &path, BINARY, false).expect("install");
        assert_eq!(
            install(Harness::Claude, &path, BINARY, false)
                .expect("again")
                .action,
            Action::UpToDate
        );
        remove(Harness::Claude, &path, false).expect("remove");
        assert_eq!(read(&path), theirs);

        // A matcher that says something is the person's, and keeps its group.
        let matched = json!({"hooks": {"PostToolUse": [
            {"matcher": "Bash", "hooks": [{"command": "saneha hook check"}]}
        ]}});
        std::fs::write(&path, matched.to_string()).expect("seed");
        remove(Harness::Claude, &path, false).expect("remove");
        assert_eq!(
            read(&path),
            json!({"hooks": {"PostToolUse": [{"matcher": "Bash", "hooks": []}]}})
        );
    }

    #[test]
    fn removing_from_a_file_that_is_not_there_makes_none() {
        let (_directory, path) = directory();
        assert_eq!(
            remove(Harness::Claude, &path, false)
                .expect("remove")
                .action,
            Action::UpToDate
        );
        assert!(!path.exists());
    }

    #[test]
    fn a_cargo_build_is_told_from_an_installed_binary() {
        assert!(is_a_build(Path::new("/r/saneha/target/debug/saneha")));
        assert!(is_a_build(Path::new("/r/target/x86_64/release/saneha")));
        assert!(!is_a_build(Path::new("/home/me/.cargo/bin/saneha")));
    }

    #[test]
    fn a_hook_written_by_hand_is_not_doubled() {
        let (_directory, path) = directory();
        let theirs = json!({"hooks": {
            "PostToolUse": [{"hooks": [
                {"type": "command", "command": "SANEHA_URL=http://x \"/a b/saneha\" hook check"}
            ]}],
            "PostToolUseFailure": [{"hooks": [
                {"type": "command", "command": "saneha hook check"}
            ]}],
            "Stop": [{"hooks": [
                {"type": "command", "command": "saneha hook wait", "asyncRewake": true}
            ]}]
        }});
        std::fs::write(&path, theirs.to_string()).expect("seed");
        let answer = install(Harness::Claude, &path, BINARY, false).expect("install");
        assert_eq!(answer.action, Action::UpToDate);
        assert_eq!(read(&path), theirs);
    }

    #[test]
    fn a_file_this_cannot_add_to_is_refused_and_left_as_it_was() {
        for (theirs, because) in [
            ("{\"hooks\": ", "not valid JSON"),
            ("// mine\n{}", "not valid JSON"),
            ("[]", "does not hold a JSON object"),
            ("{\"hooks\": []}", "\"hooks\" is not an object"),
            ("{\"hooks\": {\"Stop\": {}}}", "Stop that is not a list"),
        ] {
            let (_directory, path) = directory();
            std::fs::write(&path, theirs).expect("seed");
            for refused in [
                install(Harness::Claude, &path, BINARY, false),
                remove(Harness::Claude, &path, false),
            ] {
                let said = format!("{:#}", refused.expect_err("a refusal"));
                assert!(said.contains(because), "{theirs}: {said}");
            }
            assert_eq!(std::fs::read_to_string(&path).expect("the file"), theirs);
        }
    }

    #[test]
    fn a_dry_run_writes_nothing_and_a_missing_directory_is_not_made() {
        let (directory, path) = directory();
        let answer = install(Harness::Claude, &path, BINARY, true).expect("dry run");
        assert_eq!(answer.action, Action::Installed);
        assert!(!path.exists());

        let nowhere = directory.path().join("absent").join("settings.json");
        assert!(install(Harness::Claude, &nowhere, BINARY, false).is_err());
        assert!(!directory.path().join("absent").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_written_through_and_the_mode_is_kept() {
        use std::os::unix::fs::PermissionsExt;

        let (directory, path) = directory();
        let real = directory.path().join("dotfiles.json");
        std::fs::write(&real, "{}").expect("seed");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).expect("mode");
        std::os::unix::fs::symlink(&real, &path).expect("link");

        install(Harness::Claude, &path, BINARY, false).expect("install");
        assert!(std::fs::symlink_metadata(&path).expect("link").is_symlink());
        assert!(read(&real)["hooks"]["Stop"].is_array());
        let mode = std::fs::metadata(&real).expect("real").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn codex_gets_its_own_events_in_one_shell_string_and_gives_them_back() {
        let (_directory, path) = directory();
        let theirs = json!({"description": "mine", "hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]
        }});
        std::fs::write(&path, theirs.to_string()).expect("seed");
        let binary = "/it's/a b/saneha";
        install(Harness::Codex, &path, binary, false).expect("install");
        let after = read(&path);
        let entry = |event: &str, at: usize| after["hooks"][event][at]["hooks"][0].clone();
        let command = |verb: &str| {
            format!(
                "exec /bin/sh -c '\"$0\" hook {verb} --help </dev/null >/dev/null 2>&1 || exit 0; \
                 exec \"$0\" hook {verb} --harness codex' '/it'\\''s/a b/saneha'"
            )
        };
        let check = json!({"type": "command", "command": command("check"), "timeout": 10});
        assert_eq!(entry("UserPromptSubmit", 0), check);
        assert_eq!(entry("PostToolUse", 0), check);
        // After the person's, whose place in the list Codex knows them by.
        assert_eq!(entry("Stop", 0)["command"], "say done");
        assert_eq!(
            entry("Stop", 1),
            json!({"type": "command", "command": command("wait"), "async": true, "timeout": 86400})
        );
        assert!(after["hooks"].get("PostToolUseFailure").is_none());

        let again = install(Harness::Codex, &path, binary, false).expect("again");
        assert_eq!(again.action, Action::UpToDate);
        let moved = install(Harness::Codex, &path, BINARY, false).expect("moved");
        assert_eq!(moved.action, Action::Updated);
        let stop = &read(&path)["hooks"]["Stop"];
        assert_eq!(stop.as_array().map(Vec::len), Some(2));
        remove(Harness::Codex, &path, false).expect("remove");
        assert_eq!(read(&path), theirs);
    }

    #[test]
    fn a_codex_entry_by_hand_is_known_and_one_that_does_more_is_not() {
        let ours = |command: &str| {
            recognised(Harness::Codex, &json!({"command": command}), "wait").is_some()
        };
        assert!(ours("saneha hook wait --harness codex"));
        assert!(ours(&format!(
            "{}'/x/saneha-dev'",
            before_the_binary(Harness::Codex, "wait")
        )));
        assert!(!ours("saneha hook wait"));
        assert!(!ours("saneha hook wait --harness codex; tidy"));
        assert!(!ours(&format!(
            "{}'/x/saneha'; tidy",
            before_the_binary(Harness::Codex, "wait")
        )));
        assert!(!ours(&format!(
            "{}'/x/saneha'",
            before_the_binary(Harness::Codex, "check")
        )));
    }
}
