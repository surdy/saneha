//! `saneha skill` and `saneha init`: the instructions an agent reads, and
//! putting them where each harness will find them.
//!
//! Nothing here needs a server. `init` is run with `HOME` pointed at a
//! temporary directory holding whichever harness directories the case is
//! about, so a run says what it would say on a machine with exactly those
//! harnesses on it and touches nothing of the machine it actually runs on.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

/// The skill as the repository holds it, which is what `skill` must print and
/// what `init` must write (with the marker added).
fn repository_skill() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/saneha/SKILL.md");
    std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

/// A home directory with the given harness skills directories already in it,
/// and nothing else.
fn home_with(harnesses: &[&str]) -> TempDir {
    let home = tempfile::tempdir().expect("temporary home");
    for harness in harnesses {
        std::fs::create_dir_all(home.path().join(harness)).expect("a harness skills directory");
    }
    home
}

/// The `saneha` binary with `HOME` pointed at this home and nothing of the
/// running machine's own environment that would change the answer.
fn saneha(home: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saneha"))
        .args(args)
        .env("HOME", home.path())
        // `init` writes under these where they are set, and they are the
        // settings of whoever runs the tests.
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("run the saneha binary")
}

fn stdout_of(what: &str, output: &Output) -> String {
    assert!(
        output.status.success(),
        "{what} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn installed_at(home: &TempDir, harness: &str) -> PathBuf {
    home.path().join(harness).join("saneha").join("SKILL.md")
}

/// A home whose one harness cannot be written into: a directory sits exactly
/// where the SKILL.md goes. It is the failure a test can arrange on any
/// machine and in any container — a read-only directory is not, because a
/// process running as root writes into one regardless.
fn home_that_cannot_be_written() -> TempDir {
    let home = home_with(&[".claude/skills"]);
    std::fs::create_dir_all(installed_at(&home, ".claude/skills")).expect("a directory in the way");
    home
}

#[test]
fn skill_prints_the_file_in_the_repository_byte_for_byte() {
    let home = home_with(&[]);
    let output = saneha(&home, &["skill"]);
    assert_eq!(stdout_of("skill", &output), repository_skill());
}

#[test]
fn the_skill_says_what_a_harness_needs_to_find_and_follow_it() {
    let skill = repository_skill();
    let frontmatter = skill
        .split("\n---\n")
        .next()
        .expect("a frontmatter block")
        .to_string();
    assert!(frontmatter.starts_with("---\nname: saneha\n"), "{skill}");
    assert!(frontmatter.contains("\ndescription: "), "{skill}");
    for word in ["channel", "agent", "handoff", "saneha"] {
        assert!(
            frontmatter.to_lowercase().contains(word),
            "the description has to trigger on {word:?}: {frontmatter}"
        );
    }

    // The wake loop is the point of the skill, so its four exit codes and the
    // background rule are all there in the body.
    for said in [
        "saneha wait",
        "run_in_background",
        "SANEHA_URL",
        "saneha leave",
        "saneha close",
        "<repo>@<host>",
        // Names say the job, and Claude Code is found by its session
        // (ADR-0010), as Codex is; every other harness still passes the grant.
        "--as <repo>-<role>",
        "a bare `saneha read` is you",
    ] {
        assert!(skill.contains(said), "the skill has to say {said:?}");
    }

    // The things an agent got wrong, or would have, are said outright. Each of
    // these is a real failure somebody hit; losing the sentence brings it back.
    for said in [
        // The CLI does not carry a granted name from one command to the next.
        "the CLI does not remember the grant",
        // Two hosts running the same repository derive the same short name.
        "@saneha-review@otherhost",
        // Shell state does not survive between harness tool calls.
        "does not reach the next",
        // An unrecognised harness needs telling on every verb, not just join.
        "--harness copilot",
        // A system message wakes a plain wait and does not want an answer.
        "it needs no reply",
        // Two waits on one channel means two wakes and two replies.
        "exactly one wait at a time",
        // A close prints what arrived with it; read takes it.
        "`read` once more",
    ] {
        assert!(skill.contains(said), "the skill has to say {said:?}");
    }

    // What the two-agent rehearsal of the wake loop found missing (issue #32).
    // Each of these is a sentence an agent needed and did not have.
    for said in [
        // The example wait has to carry the identity, or a suffixed name waits
        // as somebody who never joined and exits 1 at once.
        "--timeout 3600 --as <name>",
        // And that exit 1 is the identity, not silence from the other side.
        "the identity is wrong, not that nobody wrote",
        // Anything wrapping the background wait hides saneha's exit code.
        "nothing before or after",
        // The wait prints what it woke on; the read is what takes it.
        "what marks them read",
        // The other side may not have made the channel yet.
        "retry every 10 seconds",
        // A send answers with the id of what it wrote.
        "prints the new message's id",
        // The close can land after the wake, so a closed read is the end of it.
        "you do not need to see exit 4",
        // And a closed channel is not left.
        "No `leave` is needed",
        // An hour-long background wait is safe under Claude Code.
        "foreground timeout",
        // A usage error has its own exit code, and every verb takes --as.
        "**2** wrong arguments",
        "Every verb takes `--as` and `--harness`",
    ] {
        assert!(skill.contains(said), "the skill has to say {said:?}");
    }

    // What the cross-laptop test found wrong or unclear (issue #10, and
    // docs/wake-findings.md). Each of these is a sentence an agent hesitated
    // over, or a claim the test disproved.
    for said in [
        // A channel can be created under the name you were given.
        "saneha new brisk-otter",
        // And with no name the server picks one rather than failing.
        "the server mints one",
        // `fetch` takes the attachment's id; the message's number is not one.
        "never the message's own number",
        // An environment prefix is not a wrapper around the background wait.
        "An environment prefix is none of those",
        // Copilot CLI is re-invoked by a finished background wait, tested, so
        // the foreground fallback is for Codex and the unknown only.
        "**Claude Code and Copilot CLI:**",
        "**Codex, and any harness not named above:**",
    ] {
        assert!(skill.contains(said), "the skill has to say {said:?}");
    }

    // What stops an agent going deaf: a wait nobody started again, and a long
    // command nothing can interrupt.
    for said in [
        "If you were waiting when your context was summarized or compacted",
        "start the wait again before anything else",
        // Compaction does not end a background wait, but an agent that cannot
        // tell starts one: a double wake is cheap and a missing wait is not.
        "unless you can see it still",
        "Before a long blocking command, `read`",
        "say on stderr when you have unread",
        // An agent the hooks wake must not also wait, and one they do not wake
        // must: only the notice tells the two apart (ADR-0013).
        "Then run no `saneha wait`",
        "With no such notice, the loop is yours to run",
    ] {
        assert!(skill.contains(said), "the skill has to say {said:?}");
    }

    // A handoff is the other reason to open a channel, and every sentence
    // here is a half of it the wake loop would otherwise swallow (ADR-0005).
    for said in [
        "## Handing off",
        // The vocabulary's load-bearing clause, said the same way here: the
        // channel has no mode, because one-way is a participant's posture.
        "A handoff is a message and a leave",
        // Neither side waits, which is the whole point of the section.
        "side runs the wake loop",
        // And the wake loop itself has to admit the exception.
        "unless **Joining** or",
        // `new` does not join, so the recipe would exit 1 without this line.
        "`new` joins nothing",
        // A fresh context on the same host resumes the session handing over
        // and inherits its cursor, which `send` may have moved past the doc.
        "inherits its read cursor",
        "the transcript, not your unread",
        // `leave` is the declaration; there is no flag saying "one-way".
        "not coming back to answer",
        // Nobody has joined to be mentioned when the doc is written.
        "has not joined yet",
        // Who is here decides whether waiting means anything at all.
        "nobody is going to answer you",
        // A handoff from this host leaves the file on disk already, and a
        // fetch onto it is refused — found by the run in handoff-findings.md.
        "HANDOFF.received.md",
        // Closing on receipt would strand whoever picks this up next, and
        // "its purpose is done" must not read as licence to.
        "takes no more joins",
        "never what makes it done",
        // What does take a taken handoff off the person's list: both sides
        // leave, and a channel nobody is in folds itself away. The receipt is
        // not the end of the recipe, so the leave is in it as a line.
        "you are not waiting in it either",
        "folds itself off the person's list",
        // And the one thing a leave must not be read as.
        "Leaving is not closing",
        // A join says when something is stale, and the two answers differ:
        // `init` for a stale pointer, the person for a stale binary, because
        // nothing here can tell which of binary and server is behind. No
        // re-read after `init`: since ADR-0006 the instructions come from the
        // binary, so a second `saneha skill` returns what the agent holds.
        "person before you run `saneha init`",
        "tell the person when it",
    ] {
        assert!(skill.contains(said), "the skill has to say {said:?}");
    }

    // Short enough that an agent reads the whole of it before following it.
    // The budget was 150 while a conversation was the only reason to open a
    // channel. ADR-0005 put the second reason here rather than in the schema,
    // so the skill carries the whole cost of it. The margin over the current
    // length is deliberate: the first run of the handoff sentences found a
    // defect that needed a line, and the next one will too.
    //
    // 200 became 205 when the agent picking up a handoff was told to leave.
    // The alternative was compressing sentences that were written deliberately
    // and are asserted above, which buys five lines by making the thing an
    // agent has to read harder to read — the opposite of what the budget is
    // for. A raise costs something and so is recorded; this is the second one.
    //
    // 205 became 209 for the paragraph on starting the wait again after a
    // compaction or a resume. An agent that did not missed two messages for
    // four hours. Two of its six lines were won back by refilling paragraphs
    // without changing a word of them; the rest is the third raise.
    //
    // 209 became 211 for Codex: that its hooks may be there, and that a saneha
    // command in its sandbox reaches no server.
    //
    // 211 became 218 for the hooks doing the waiting under Claude Code. The
    // loop stays for a session without them, so nothing could be taken out.
    // Two of the lines are for `init`, which now edits the person's settings.
    let lines = skill.lines().count();
    assert!(
        lines <= 218,
        "the skill is {lines} lines; keep it within 218"
    );

    // CONTEXT.md's avoid-list: the machine part of an identity is the host.
    assert!(
        !skill.contains("this machine's short hostname"),
        "the host is called the host"
    );
}

#[test]
fn init_installs_into_every_harness_that_is_there() {
    let home = home_with(&[".claude/skills", ".copilot/skills"]);
    let output = saneha(&home, &["init"]);
    let said = stdout_of("init", &output);

    // The marker is the last field of the frontmatter, so name and description
    // stay where a harness and a reader both expect them.
    // No version in it: the pointer must not move when the version does.
    let marker = "saneha-managed: true\n---\n".to_string();
    for harness in [".claude/skills", ".copilot/skills"] {
        let path = installed_at(&home, harness);
        let written = std::fs::read_to_string(&path).expect("the installed skill");
        assert!(written.starts_with("---\nname: saneha\n"), "{written}");
        assert!(written.contains(&marker), "{written}");
        // What is installed is a pointer at the binary, not a copy of the
        // instructions: the frontmatter is the skill's, so a harness loads it
        // at the same moments, and the body says where to get the rest.
        assert_eq!(
            written
                .split("\n---\n")
                .next()
                .expect("frontmatter")
                .to_string()
                + "\n---\n",
            repository_skill()
                .split("\n---\n")
                .next()
                .expect("frontmatter")
                .to_string()
                + "\nsaneha-managed: true\n---\n"
        );
        assert!(written.contains("Run `saneha skill`"), "{written}");
        assert!(
            !written.contains("## The wake loop"),
            "the instructions must not be copied into the installed file: {written}"
        );
        assert!(
            said.contains("installed") && said.contains(&path.display().to_string()),
            "{said}"
        );
    }
    assert!(
        said.contains("Claude Code") && said.contains("Copilot CLI"),
        "{said}"
    );
}

#[test]
fn a_second_init_says_it_is_up_to_date_and_leaves_the_file_alone() {
    let home = home_with(&[".claude/skills"]);
    stdout_of("first init", &saneha(&home, &["init"]));

    let path = installed_at(&home, ".claude/skills");
    let first = std::fs::read_to_string(&path).expect("the installed skill");
    let before = std::fs::metadata(&path).expect("metadata").modified().ok();

    let said = stdout_of("second init", &saneha(&home, &["init"]));
    assert!(said.contains("up to date"), "{said}");
    assert!(!said.contains("installed"), "{said}");
    assert_eq!(
        std::fs::read_to_string(&path).expect("still there"),
        first,
        "an up-to-date install must not rewrite the file"
    );
    assert_eq!(
        std::fs::metadata(&path).expect("metadata").modified().ok(),
        before
    );
}

#[test]
fn an_older_saneha_skill_is_updated_in_place() {
    let home = home_with(&[".claude/skills"]);
    let path = installed_at(&home, ".claude/skills");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("the saneha directory");
    std::fs::write(
        &path,
        // A version in the marker is the shape every pointer written before
        // 0.2.0 has, so this is also the upgrade every machine will do once.
        "---\nname: saneha\nsaneha-managed: 0.0.1\n---\n\nwhatever it used to say\n",
    )
    .expect("an older skill");

    let said = stdout_of("init", &saneha(&home, &["init"]));
    assert!(said.contains("updated"), "{said}");
    let written = std::fs::read_to_string(&path).expect("the installed skill");
    assert!(written.contains("Run `saneha skill`"), "{written}");
    assert!(written.contains("saneha-managed: true\n"), "{written}");
}

#[test]
fn a_skill_saneha_did_not_write_is_skipped_and_left_exactly_as_it_was() {
    let home = home_with(&[".claude/skills"]);
    let path = installed_at(&home, ".claude/skills");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("the saneha directory");
    let theirs = "---\nname: saneha\ndescription: somebody else's skill of the same name\n---\n\nhands off\n";
    std::fs::write(&path, theirs).expect("somebody else's skill");

    let output = saneha(&home, &["init"]);
    let said = stdout_of("init", &output);
    assert!(said.contains("skipped"), "{said}");
    assert!(
        said.contains("saneha-managed"),
        "the reason has to say why: {said}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("still there"),
        theirs,
        "a file saneha does not own must not be touched"
    );
}

#[test]
fn a_neighbouring_skill_is_never_looked_at() {
    let home = home_with(&[".claude/skills"]);
    let neighbour = home.path().join(".claude/skills/notesmith-memory/SKILL.md");
    std::fs::create_dir_all(neighbour.parent().expect("parent")).expect("a neighbour");
    let theirs = "---\nname: notesmith-memory\n---\n\nnothing to do with saneha\n";
    std::fs::write(&neighbour, theirs).expect("a neighbouring skill");

    stdout_of("init", &saneha(&home, &["init"]));
    assert_eq!(
        std::fs::read_to_string(&neighbour).expect("still there"),
        theirs
    );
    assert!(installed_at(&home, ".claude/skills").is_file());
}

#[test]
fn a_harness_that_is_not_installed_gets_no_directory_made_for_it() {
    let home = home_with(&[".claude/skills"]);
    let said = stdout_of("init", &saneha(&home, &["init"]));

    for absent in [".copilot", ".agents"] {
        assert!(
            !home.path().join(absent).exists(),
            "init must not invent {absent}"
        );
    }
    assert!(!said.contains("Copilot CLI"), "{said}");
    assert!(!said.contains("Codex"), "{said}");
}

#[test]
fn codex_is_installed_into_the_agents_directory() {
    let home = home_with(&[".agents/skills"]);
    let said = stdout_of("init", &saneha(&home, &["init"]));
    assert!(said.contains("Codex"), "{said}");
    assert!(installed_at(&home, ".agents/skills").is_file());
}

#[test]
fn no_harness_at_all_is_said_plainly_and_is_not_a_failure() {
    let home = home_with(&[]);
    let output = saneha(&home, &["init"]);
    let said = stdout_of("init", &output);
    assert!(said.contains("no harness found"), "{said}");
    // The paths it looked at are named, so a person can see what to make.
    assert!(said.contains("~/.claude/skills"), "{said}");
    assert!(said.contains("~/.agents/skills"), "{said}");
    assert!(!home.path().join(".claude").exists());
}

#[test]
fn a_dry_run_says_what_would_happen_and_writes_nothing() {
    let home = home_with(&[".claude/skills", ".copilot/skills"]);
    let said = stdout_of("dry run", &saneha(&home, &["init", "--dry-run"]));

    assert!(said.contains("dry run"), "{said}");
    assert!(said.contains("installed"), "{said}");
    for harness in [".claude/skills", ".copilot/skills"] {
        assert!(
            !installed_at(&home, harness).exists(),
            "a dry run must not write"
        );
        assert!(
            !home.path().join(harness).join("saneha").exists(),
            "a dry run must not even make the directory"
        );
    }
}

#[test]
fn init_json_says_the_same_thing_a_program_can_read() {
    let home = home_with(&[".claude/skills"]);
    let said = stdout_of("init --json", &saneha(&home, &["init", "--json"]));
    let answer: serde_json::Value = serde_json::from_str(&said).expect("JSON");

    // An object rather than the bare array this printed before ADR-0007:
    // `init` now does two things and the answer has to be able to say both.
    // The pointers moved under `skills` rather than staying at the top level,
    // because a shape that is sometimes an array and sometimes an object is
    // worse for a reader than one that changed once.
    let outcomes = answer["skills"].as_array().expect("an array of skills");
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0]["harness"], "Claude Code");
    assert_eq!(outcomes[0]["action"], "installed");
    assert_eq!(
        outcomes[0]["path"],
        installed_at(&home, ".claude/skills").display().to_string()
    );

    // No `--url`, so there is nothing to say about the address, and the key
    // is present and null rather than absent: a reader that always looks is
    // easier to write than one that has to check first.
    assert!(
        answer["url"].is_null(),
        "an init without --url says nothing about the address: {said}"
    );
}

/// Both output modes have to agree about whether the run worked. `--json`
/// returning early past the failure count is how a caller ends up believing an
/// install landed that did not.
#[test]
fn a_failed_write_exits_one_however_the_answer_was_asked_for() {
    for mode in [vec!["init"], vec!["init", "--json"]] {
        let home = home_that_cannot_be_written();
        let output = saneha(&home, &mode);
        assert!(
            !output.status.success(),
            "{mode:?} must not exit 0 after a failed write: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(output.status.code(), Some(1), "{mode:?}");
        // What did happen is still printed, whichever mode asked.
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(said.contains("failed"), "{mode:?}: {said}");
        // And the error says so on standard error, not only in the code.
        let complaint = String::from_utf8_lossy(&output.stderr);
        assert!(complaint.contains("could not be written"), "{complaint}");
    }
}

/// A dry run has to predict the real run. Reporting `installed` for a path a
/// real run cannot write is the one way a dry run can lie.
#[test]
fn a_dry_run_calls_a_write_that_cannot_happen_a_failure() {
    let home = home_that_cannot_be_written();
    let output = saneha(&home, &["init", "--dry-run"]);
    let said = String::from_utf8_lossy(&output.stdout);

    // The skill's line: the hooks beside it can be written, and have their own.
    let skill = said.lines().find(|line| line.contains("SKILL.md"));
    assert!(
        skill.is_some_and(|line| line.starts_with("failed")),
        "{said}"
    );
    assert_eq!(output.status.code(), Some(1));
    // The directory that is in the way is still a directory.
    assert!(installed_at(&home, ".claude/skills").is_dir());
}

/// The write is a rename onto the destination, so nothing is left beside it
/// and the destination is never a half-written file.
#[test]
fn the_write_leaves_no_temporary_file_behind() {
    let home = home_with(&[".claude/skills"]);
    stdout_of("init", &saneha(&home, &["init"]));

    let directory = home.path().join(".claude/skills/saneha");
    let left: Vec<String> = std::fs::read_dir(&directory)
        .expect("the saneha directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into()
        })
        .collect();
    assert_eq!(left, vec!["SKILL.md".to_string()], "{left:?}");

    // And again over an existing file, which is the rename-onto-it case.
    stdout_of("second init", &saneha(&home, &["init"]));
    let left = std::fs::read_dir(&directory).expect("still there").count();
    assert_eq!(left, 1);
}
