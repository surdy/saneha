//! Claude Code's settings file, and the two hook entries `saneha init --hooks`
//! puts in it (ADR-0013).
//!
//! The file is the person's. It holds their permissions and other tools'
//! hooks, so everything this does not understand is a reason to stop and say
//! so, and everything it does not own is written back as it was found.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Map, Value};

use crate::skill::Action;

/// How long Claude Code lets a held wait run, in seconds. It enforces
/// `timeout` on an `asyncRewake` hook and discards the output of one it
/// cancels, and the next is started only when another turn ends, so this is
/// also how long an idle session stays reachable: a day.
pub const WAIT_TIMEOUT: u64 = 24 * 60 * 60;

/// How long it lets a check run. The check bounds itself well under this;
/// this is for whatever that did not think of.
const CHECK_TIMEOUT: u64 = 10;

/// The two hooks: the event, and the `saneha hook` verb it runs.
const HOOKS: &[(&str, &str)] = &[("PostToolUse", "check"), ("Stop", "wait")];

/// What happened to the settings file.
#[derive(Debug, serde::Serialize)]
pub struct Installed {
    pub path: PathBuf,
    pub action: Action,
    /// The binary the hooks run.
    pub command: String,
}

/// Where Claude Code keeps its user settings: under `CLAUDE_CONFIG_DIR` when
/// that is set, as Claude Code itself reads it, else `~/.claude`.
pub fn path(home: &Path) -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"))
        .join("settings.json")
}

/// Puts the two hooks into the settings file at `path`, running `command`.
///
/// Refuses, writing nothing, when Claude Code has no directory here or the
/// file is not one this can add to without guessing.
pub fn install(path: &Path, command: &str, dry_run: bool) -> Result<Installed> {
    let shown = path.display();
    if !path.parent().is_some_and(Path::is_dir) {
        return Err(anyhow!(
            "there is no Claude Code directory to hold {shown}, so no hooks were installed"
        ));
    }
    let before = match std::fs::read_to_string(path) {
        Ok(raw) => Some(raw),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(anyhow::Error::new(err).context(format!("could not read {shown}"))),
    };
    let mut settings = match before.as_deref().map(str::trim) {
        None | Some("") => Value::Object(Map::new()),
        Some(raw) => serde_json::from_str(raw)
            .with_context(|| format!("{shown} is not valid JSON, so it was left alone"))?,
    };
    let changed =
        merge(&mut settings, command).with_context(|| format!("{shown} was left alone"))?;

    let action = match (changed, &before) {
        (false, _) => Action::UpToDate,
        (true, None) => Action::Installed,
        (true, Some(_)) => Action::Updated,
    };
    if changed && !dry_run {
        write(
            path,
            &format!("{}\n", serde_json::to_string_pretty(&settings)?),
        )
        .with_context(|| format!("could not write {shown}"))?;
    }
    Ok(Installed {
        path: path.to_path_buf(),
        action,
        command: command.to_string(),
    })
}

/// Adds what is missing, and answers whether anything was.
fn merge(settings: &mut Value, command: &str) -> Result<bool> {
    let before = settings.clone();
    let hooks = settings
        .as_object_mut()
        .ok_or_else(|| anyhow!("it does not hold a JSON object"))?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow!("its \"hooks\" is not an object"))?;

    for (event, verb) in HOOKS {
        let groups = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| anyhow!("its \"hooks\" has a {event} that is not a list"))?;
        let ours = groups
            .iter_mut()
            .filter_map(|group| group.get_mut("hooks")?.as_array_mut())
            .flatten()
            .find_map(|handler| Some((recognised(handler, verb)?, handler)));
        match ours {
            // Written by hand as one shell string, and doing the job already.
            Some((Form::Shell, _)) => {}
            // Ours, from a binary that may since have moved. A timeout that is
            // there is kept, being the one number a person might have tuned.
            Some((Form::Exec, handler)) => {
                for (key, value) in handler_for(verb, command) {
                    if key != "timeout" || handler.get("timeout").is_none() {
                        handler[&key] = value;
                    }
                }
            }
            None => groups.push(json!({"hooks": [handler_for(verb, command)]})),
        }
    }
    Ok(*settings != before)
}

/// The entry for one verb. `args` makes it exec form: no shell to quote a path
/// for, and the harness itself is the parent, which is how a held wait knows
/// when to end.
fn handler_for(verb: &str, command: &str) -> Map<String, Value> {
    let mut handler = Map::new();
    handler.insert("type".to_string(), json!("command"));
    handler.insert("command".to_string(), json!(command));
    handler.insert("args".to_string(), json!(["hook", verb]));
    if verb == "wait" {
        handler.insert("asyncRewake".to_string(), json!(true));
        handler.insert("timeout".to_string(), json!(WAIT_TIMEOUT));
    } else {
        handler.insert("timeout".to_string(), json!(CHECK_TIMEOUT));
    }
    handler
}

enum Form {
    Exec,
    Shell,
}

/// Whether a handler already runs `saneha hook <verb>`, and how it is written.
fn recognised(handler: &Value, verb: &str) -> Option<Form> {
    let command = handler.get("command")?.as_str()?;
    if let Some(args) = handler.get("args") {
        let named = Path::new(command).file_stem()? == "saneha";
        return (named && *args == json!(["hook", verb])).then_some(Form::Exec);
    }
    let bare = command.replace(['"', '\''], "");
    bare.trim()
        .ends_with(&format!("saneha hook {verb}"))
        .then_some(Form::Shell)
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
        serde_json::from_str(&std::fs::read_to_string(path).expect("the settings")).expect("JSON")
    }

    #[test]
    fn a_fresh_install_writes_both_and_a_second_changes_nothing() {
        let (_directory, path) = directory();
        let first = install(&path, BINARY, false).expect("install");
        assert_eq!(first.action, Action::Installed);
        assert_eq!(
            read(&path),
            json!({"hooks": {
                "PostToolUse": [{"hooks": [{
                    "type": "command", "command": BINARY, "args": ["hook", "check"],
                    "timeout": 10
                }]}],
                "Stop": [{"hooks": [{
                    "type": "command", "command": BINARY, "args": ["hook", "wait"],
                    "asyncRewake": true, "timeout": 86400
                }]}]
            }})
        );

        let bytes = std::fs::read(&path).expect("the settings");
        let second = install(&path, BINARY, false).expect("install again");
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
        install(&path, BINARY, false).expect("install");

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
        install(&path, "/old/saneha", false).expect("install");
        let mut settings = read(&path);
        settings["hooks"]["Stop"][0]["hooks"][0]["timeout"] = json!(7200);
        std::fs::write(&path, settings.to_string()).expect("tune");

        let again = install(&path, BINARY, false).expect("install again");
        assert_eq!(again.action, Action::Updated);
        let after = read(&path);
        let stop = &after["hooks"]["Stop"];
        assert_eq!(stop.as_array().map(Vec::len), Some(1));
        assert_eq!(stop[0]["hooks"][0]["command"], BINARY);
        assert_eq!(stop[0]["hooks"][0]["timeout"], 7200);
    }

    #[test]
    fn a_hook_written_by_hand_is_not_doubled() {
        let (_directory, path) = directory();
        let theirs = json!({"hooks": {
            "PostToolUse": [{"hooks": [
                {"type": "command", "command": "SANEHA_URL=http://x \"/a b/saneha\" hook check"}
            ]}],
            "Stop": [{"hooks": [
                {"type": "command", "command": "saneha hook wait", "asyncRewake": true}
            ]}]
        }});
        std::fs::write(&path, theirs.to_string()).expect("seed");
        let answer = install(&path, BINARY, false).expect("install");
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
            let refused = install(&path, BINARY, false).expect_err("a refusal");
            let said = format!("{refused:#}");
            assert!(said.contains(because), "{theirs}: {said}");
            assert_eq!(std::fs::read_to_string(&path).expect("the file"), theirs);
        }
    }

    #[test]
    fn a_dry_run_writes_nothing_and_a_missing_directory_is_not_made() {
        let (directory, path) = directory();
        let answer = install(&path, BINARY, true).expect("dry run");
        assert_eq!(answer.action, Action::Installed);
        assert!(!path.exists());

        let nowhere = directory.path().join("absent").join("settings.json");
        assert!(install(&nowhere, BINARY, false).is_err());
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

        install(&path, BINARY, false).expect("install");
        assert!(std::fs::symlink_metadata(&path).expect("link").is_symlink());
        assert!(read(&real)["hooks"]["Stop"].is_array());
        let mode = std::fs::metadata(&real).expect("real").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
