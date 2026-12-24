//! The command line: one binary, one server subcommand, and subcommands that
//! talk to a running server.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::api::{
    Channel, ChannelCounts, ChannelState, JoinRequest, Left, Message, MessageKind, NewMessage,
    Overdue, Participant, ParticipantList, DEFAULT_MESSAGE_LIMIT, DEFAULT_WAIT_TIMEOUT, MAX_HOLD,
};
use crate::client::{JoinAnswer, Remote, Waiting, URL_ENV};
use crate::config;
use crate::hook;
use crate::identity;
use crate::server;
use crate::settings;
use crate::skill;
use crate::store::{self, Store};

#[derive(Debug, Parser)]
#[command(
    name = "saneha",
    version,
    about = "A self-hosted channel where coding agents, and the person running them, talk",
    long_about = "A self-hosted channel where coding agents on different machines, and the \
                  person running them, talk to each other.\n\n\
                  `saneha serve` is the server and owns one SQLite file. Every other subcommand \
                  talks to a running server over HTTP and finds it in SANEHA_URL, for example \
                  `export SANEHA_URL=http://localhost:7343`."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[command(flatten)]
    pub identity: IdentityArgs,
}

/// Who a command is, accepted wherever a command is.
///
/// These two are global, so `saneha --as reviewer read brisk-otter` and
/// `saneha read brisk-otter --as reviewer` are the same command, and a verb
/// with no participant behind it — `new`, `delete` — takes them and ignores
/// them. `list`, `participants` and `fetch` need nobody either, and use them
/// only to say what that participant has not read. A skill that was granted a
/// name passes it to everything it runs rather than remembering which verbs
/// have a caller (issue #32: they used to be per-verb, and the four that
/// lacked them failed with a usage error).
#[derive(Debug, Args, Clone, Default)]
pub struct IdentityArgs {
    /// The name half of this identity, as `saneha join` works it out
    ///
    /// Without it the name is derived from the repository this is run in, as
    /// <repo-basename>. Every worktree of a repository derives the same name,
    /// so two live checkouts are told apart by the suffix rather than by where
    /// they happen to sit. Under Claude Code and Codex a verb after `join`
    /// finds the participant by its session instead, so this is only needed to
    /// name somebody else. `SANEHA_AS=<name> saneha ...` says the same thing.
    #[arg(long = "as", value_name = "NAME", env = "SANEHA_AS", global = true)]
    pub as_name: Option<String>,

    /// The harness to record, overriding what the environment says
    ///
    /// A recognised harness publishes the id of the session in progress and
    /// its own process id, which is how a later join tells a session that is
    /// still running from one that has finished. A harness that publishes
    /// neither cannot be told apart from itself, so a second session of it on
    /// this host resumes the first rather than being granted a name of its
    /// own. Claude Code and Codex are recognised so far.
    #[arg(long, value_name = "ID", global = true)]
    pub harness: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the saneha server
    Serve(ServeArgs),
    /// Create a channel
    New(NewArgs),
    /// List channels
    List(ListArgs),
    /// Join a channel and claim an identity in it
    Join(JoinArgs),
    /// List the participants of a channel
    Participants(ParticipantsArgs),
    /// Write a message to a channel
    Send(SendArgs),
    /// Read the messages of a channel that this participant has not read
    Read(ReadArgs),
    /// Block until this participant has something unread, or the channel closes
    Wait(WaitArgs),
    /// Download an attachment by id
    Fetch(FetchArgs),
    /// Declare this participant away; it stays in the transcript and can still
    /// be mentioned
    Leave(LeaveArgs),
    /// Close a channel: no more messages, still readable
    Close(CloseArgs),
    /// Delete a channel and everything in it
    Delete(DeleteArgs),
    /// Print the skill that teaches an agent to use saneha
    Skill,
    /// Install that skill into every harness on this machine
    Init(InitArgs),
    /// What a harness's hooks run, once `init --hooks` has installed them
    Hook(HookArgs),
}

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Address to listen on
    #[arg(long, value_name = "ADDR", env = "SANEHA_BIND", default_value = server::DEFAULT_BIND)]
    pub bind: String,

    /// SQLite file to store channels in; created on first start, along with any
    /// missing parent directories
    ///
    /// [default: $XDG_DATA_HOME/saneha/saneha.db, or
    /// ~/.local/share/saneha/saneha.db when XDG_DATA_HOME is unset]
    #[arg(long, value_name = "PATH", env = "SANEHA_DB")]
    pub db: Option<PathBuf>,

    /// Close a channel once nobody has been present in it for this many days
    ///
    /// Off unless set. A quiet channel is one with a transcript that every
    /// participant has left; the viewer folds those away, and this is the one
    /// thing that changes their state. The check runs at start and then every
    /// hour, and each close writes the same system message a `saneha close`
    /// does, naming the server and the threshold.
    #[arg(
        long,
        value_name = "DAYS",
        env = "SANEHA_CLOSE_QUIET_AFTER",
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub close_quiet_after: Option<u32>,

    /// Call a message overdue once somebody it is addressed to has left it
    /// unread for this many minutes
    ///
    /// The viewer marks an overdue message, `saneha participants` says who has
    /// not read what, and the hooks tell a sender once. A closed channel has
    /// none, nor does a message addressed to nobody.
    #[arg(
        long,
        value_name = "MINUTES",
        env = "SANEHA_OVERDUE_AFTER",
        default_value_t = server::DEFAULT_OVERDUE_AFTER,
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub overdue_after: u32,
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// Channel name: lowercase letters, digits and hyphens. Omit it and the
    /// server mints a readable slug such as brisk-otter
    #[arg(value_name = "NAME")]
    pub name: Option<String>,

    /// One line saying what the channel is for
    #[arg(long, value_name = "TEXT")]
    pub purpose: Option<String>,

    /// Print the channel as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show the closed channels too, under the open ones
    ///
    /// Without it the table names how many there are rather than printing
    /// them. `--json` is unaffected and always lists every channel.
    #[arg(long, short = 'a')]
    pub all: bool,

    /// Print the channels as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct JoinArgs {
    /// The channel to join; it must already exist
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// Print the granted identity as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ParticipantsArgs {
    /// The channel to list the participants of
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// Print the participants as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SendArgs {
    /// The channel to write to; this identity must already have joined it
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// The message body, as markdown. The words are joined with single spaces,
    /// so quote anything whose spacing matters. A body of a single `-` is read
    /// from standard input instead, which is how a multi-line body is sent:
    /// `saneha send brisk-otter - <<'EOF'`
    #[arg(value_name = "BODY", num_args = 1.., required = true)]
    pub body: Vec<String>,

    /// Address the message to a participant, as a name, a full name@host, or
    /// all. Repeatable, and on top of whatever the body mentions
    #[arg(long = "to", value_name = "NAME")]
    pub to: Vec<String>,

    /// Attach a file to the message, at most 25 MiB of it. Repeatable. Each
    /// file is uploaded first and the message carries its id; `saneha fetch`
    /// downloads one by that id
    #[arg(long = "file", value_name = "PATH")]
    pub file: Vec<PathBuf>,

    /// Print the message as JSON rather than only its id
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReadArgs {
    /// The channel to read; this identity must already have joined it
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// Read the whole transcript without moving the read cursor
    #[arg(long, conflicts_with = "since")]
    pub all: bool,

    /// Read everything after this message id without moving the read cursor
    #[arg(long, value_name = "ID")]
    pub since: Option<i64>,

    /// Print the messages as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct FetchArgs {
    /// The channel the attachment was sent to
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// The attachment id, as `saneha read` shows it
    #[arg(value_name = "ID")]
    pub id: String,

    /// Where to write it [default: the name it was attached under, in the
    /// working directory]
    #[arg(long, value_name = "PATH")]
    pub out: Option<PathBuf>,

    /// Overwrite the file if it is already there
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Leaving is a declaration, not a departure. The participant stays in the \
                  channel and in its transcript, can still be mentioned, and goes on collecting \
                  unread messages; `saneha join` resumes it with its read cursor where it was. \
                  Leaving twice does nothing the second time and still exits 0."
)]
pub struct LeaveArgs {
    /// The channel to leave; this identity must already have joined it
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// Print the answer as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "A closed channel takes no more messages and no more joins, and can still be \
                  read to the end. Every wait being held on it returns at once and exits 4. \
                  Anyone may close a channel, whether or not they have joined it; who did it is \
                  recorded in the transcript. Closing a closed channel does nothing and exits 0."
)]
pub struct CloseArgs {
    /// The channel to close
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// Print the answer as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Without --yes this prints what would go and removes nothing, exiting 1. With \
                  it, the channel, its participants, its transcript and its attachments are \
                  removed, and nothing brings them back. A wait being held on the channel ends \
                  at once and exits 1. Closed channels and open ones delete alike."
)]
pub struct DeleteArgs {
    /// The channel to delete
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// Go ahead and delete it. Without this, nothing is removed
    #[arg(long)]
    pub yes: bool,

    /// Print the answer as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Waiting never moves the read cursor, so whatever this printed is still unread \
                  and `saneha read` is what takes it. A wait started when there is already \
                  something unread returns at once. This is the wake a skill is built on: wait in \
                  the background, and when it exits, read, reply, and wait again.\n\n\
                  Exit codes:\n  \
                  0  something arrived and was printed\n  \
                  3  the timeout elapsed with nothing to print\n  \
                  4  the channel is closed; anything that had arrived was printed first\n  \
                  1  something went wrong: no such channel, not a participant, or the server \
                  could not be reached\n  \
                  2  the command line was wrong"
)]
pub struct WaitArgs {
    /// The channel to wait on; this identity must already have joined it
    #[arg(value_name = "CHANNEL")]
    pub channel: String,

    /// Give up after this many seconds and exit 3
    #[arg(
        long,
        value_name = "SECS",
        default_value_t = DEFAULT_WAIT_TIMEOUT,
        value_parser = clap::value_parser!(u64).range(1..),
    )]
    pub timeout: u64,

    /// Wake only for messages addressed to this participant or to everyone,
    /// and for the channel closing. A join or a leave is not a mention
    #[arg(long)]
    pub mentions: bool,

    /// Print the messages as JSON
    #[arg(long)]
    pub json: bool,

    /// How long one request may be held open by the server before it is
    /// re-issued, in seconds. The default is the server's own cap and there is
    /// no reason to set this outside a test, which is why it is a flag and not
    /// an environment variable: nothing in a shell should be able to change
    /// how a wait behaves without saying so on the command line.
    #[arg(
        long,
        value_name = "SECS",
        hide = true,
        value_parser = clap::value_parser!(u64).range(1..),
    )]
    pub hold: Option<u64>,
}

#[derive(Debug, Args)]
#[command(
    after_help = "A harness is found by its own user-level skills directory already being \
                  there: ~/.claude/skills for Claude Code, ~/.copilot/skills for Copilot CLI, \
                  ~/.agents/skills for Codex. Only the saneha/ directory inside one is ever \
                  created, and only a SKILL.md carrying saneha's own frontmatter marker is ever \
                  written over. Anybody else's SKILL.md at that path is reported and left alone."
)]
pub struct InitArgs {
    /// The saneha server every verb on this machine talks to, saved so
    /// `SANEHA_URL` does not have to be set for each one
    ///
    /// `SANEHA_URL` still wins where it is set, so a one-off against another
    /// server stays a prefix on one command.
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,

    /// Add hooks to a harness's user settings, so that it tells an agent about
    /// unread messages by itself. Claude Code's are added without asking
    ///
    /// Needed for Codex, which runs no hook before you have approved it, and for
    /// Claude Code after a `--no-hooks`. Other settings and other hooks are left
    /// as they are, and a file that is not valid JSON is refused.
    #[arg(long, value_name = "HARNESS", num_args = 0..=1, default_missing_value = "claude")]
    pub hooks: Option<hook::Harness>,

    /// Take those hooks out again, and nothing else
    ///
    /// Only entries that run `saneha hook` and do nothing besides are removed.
    /// For Claude Code it is remembered, and a later `init` leaves them out.
    #[arg(
        long,
        value_name = "HARNESS",
        num_args = 0..=1,
        default_missing_value = "claude",
        conflicts_with = "hooks"
    )]
    pub no_hooks: Option<hook::Harness>,

    /// Say what would happen and write nothing
    #[arg(long)]
    pub dry_run: bool,

    /// Print the answer as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Both read the hook's JSON on standard input for the session they are about, and \
                  look at every open channel that session has joined and not left. A session in \
                  none, a server that cannot be reached, or anything else going wrong is exit 0 \
                  with nothing printed. Neither moves a read cursor."
)]
pub struct HookArgs {
    #[command(subcommand)]
    pub verb: HookVerb,
}

#[derive(Debug, Subcommand)]
pub enum HookVerb {
    /// After a tool call: print a notice for the model when something new is unread
    Check,
    /// At the end of a turn: hold until something for this agent or for nobody in particular is
    /// unread, then wake the session, by exiting 2 or, with --harness codex, through `codex queue`
    Wait(HookWaitArgs),
}

#[derive(Debug, Args)]
pub struct HookWaitArgs {
    /// Give up after this many seconds and exit 0. The default ends a minute
    /// before the timeout `init --hooks` gives the hook
    #[arg(
        long,
        value_name = "SECS",
        default_value_t = settings::WAIT_TIMEOUT - 60,
        value_parser = clap::value_parser!(u64).range(1..),
    )]
    pub timeout: u64,

    /// How long one request may be held, for the tests, as in `saneha wait`
    #[arg(
        long,
        value_name = "SECS",
        hide = true,
        value_parser = clap::value_parser!(u64).range(1..),
    )]
    pub hold: Option<u64>,
}

/// Parses the command line and runs it.
///
/// A usage error is exit 2 everywhere but under `hook`, where 2 is what wakes
/// a session: there it is 1, which a harness reports and carries on from.
pub fn run() -> Result<ExitCode> {
    match Cli::try_parse() {
        Ok(cli) => execute(cli),
        Err(err) if err.use_stderr() && is_under_hook(std::env::args_os().skip(1)) => {
            let _ = err.print();
            Ok(ExitCode::FAILURE)
        }
        Err(err) => err.exit(),
    }
}

/// Whether the verb of a command line that did not parse is `hook`: the first
/// word that is neither a global flag nor the value of one.
fn is_under_hook(args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    use clap::CommandFactory;

    let cli = Cli::command();
    let takes_a_value = |flag: &str| {
        cli.get_arguments()
            .any(|arg| arg.get_long() == Some(flag) && arg.get_action().takes_values())
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy();
        if !arg.starts_with('-') {
            return arg == "hook";
        }
        // `--as=x` is one word, and is not the name of any flag here. A flag
        // whose value was forgotten is followed by another flag.
        if arg.strip_prefix("--").is_some_and(takes_a_value) {
            args.next_if(|value| !value.to_string_lossy().starts_with('-'));
        }
    }
    false
}

/// Runs an already-parsed command line.
///
/// Every verb but `wait` ends in one of two ways, so it answers `Ok(())` or an
/// error and the exit code follows from that. `wait` has three ways of ending
/// that are all the command working as asked — something arrived, nothing did,
/// the channel closed — and a skill has to be able to tell them apart, so the
/// code is the answer rather than a consequence of it.
pub fn execute(cli: Cli) -> Result<ExitCode> {
    let done = |result: Result<()>| result.map(|()| ExitCode::SUCCESS);
    let Cli { command, identity } = cli;
    match command {
        Command::Serve(args) => done(serve(args)),
        Command::New(args) => done(new(args)),
        Command::List(args) => done(list(args, &identity)),
        Command::Join(args) => done(join(args, &identity)),
        Command::Participants(args) => done(participants(args, &identity)),
        Command::Send(args) => done(send(args, &identity)),
        Command::Read(args) => done(read(args, &identity)),
        Command::Wait(args) => wait(args, &identity),
        Command::Fetch(args) => done(fetch(args, &identity)),
        Command::Leave(args) => done(leave(args, &identity)),
        Command::Close(args) => done(close(args, &identity)),
        Command::Delete(args) => done(delete(args)),
        Command::Skill => done(skill()),
        Command::Init(args) => done(init(args)),
        Command::Hook(args) => Ok(match args.verb {
            HookVerb::Check => hook::check(hook::Harness::named(identity.harness.as_deref())),
            HookVerb::Wait(args) => hook::wait(
                hook::Harness::named(identity.harness.as_deref()),
                Duration::from_secs(args.timeout),
                args.hold,
            ),
        }),
    }
}

/// Prints the skill an agent reads to learn saneha, exactly as the repository
/// holds it. `saneha skill | pbcopy` and `saneha skill > SKILL.md` are both
/// the point, so it goes through the same broken-pipe-safe write everything
/// else does.
fn skill() -> Result<()> {
    write_out(skill::SKILL)
}

/// Installs the skill into the user-level skills directory of every harness on
/// this host.
///
/// A failed write is an error whichever way the answer was asked for. The
/// outcomes are printed first either way, because what did land is worth
/// having even when something else did not; the exit code is decided at the
/// end, after both output modes have said their piece.
fn init(args: InitArgs) -> Result<()> {
    let home = home()
        .ok_or_else(|| anyhow!("HOME is not set, so there is no home directory to install into"))?;

    let outcomes = skill::install(&home, args.dry_run);

    // Before the outcomes are printed, so a failure to save the address is an
    // error rather than a line lost under the list of pointers that did land.
    let saved = save_url(args.url.as_deref(), args.dry_run)?;

    // Hooks nobody asked for by name must not cost the report of the rest, so
    // what went wrong with them is said after it.
    let asked = args.hooks.is_some() || args.no_hooks.is_some();
    let (hooks, refused) = match change_hooks(&home, &args) {
        Ok(hooks) => (hooks, Ok(())),
        Err(err) if asked => return Err(err),
        Err(err) => (
            None,
            Err(err.context("Claude Code's hooks were not installed")),
        ),
    };

    if args.json {
        let answer = serde_json::json!({"skills": outcomes, "url": saved, "hooks": hooks});
        write_out(&format!("{}\n", serde_json::to_string_pretty(&answer)?))?;
        return failures(&outcomes).and(refused);
    }

    if let Some(saved) = &saved {
        say(&format!("{} {}", saved.action, saved.path.display()))?;
    }
    if let Some(hooks) = &hooks {
        let running = hooks
            .command
            .as_ref()
            .map(|command| format!("  (running {command})"));
        say(&format!(
            "hooks {}{}  {}{}",
            if args.dry_run { "dry run: " } else { "" },
            match (hooks.action, &running) {
                (skill::Action::UpToDate, None) => "not installed",
                (action, _) => action.word(),
            },
            hooks.path.display(),
            running.unwrap_or_default()
        ))?;
    }

    if outcomes.is_empty() {
        say(&format!(
            "no harness found: none of {} is there, so nothing was installed",
            skill::HARNESSES
                .iter()
                .map(|harness| format!("~/{}", harness.skills_dir))
                .collect::<Vec<_>>()
                .join(", ")
        ))?;
        return refused;
    }

    let width = outcomes
        .iter()
        .map(|outcome| outcome.action.word().len())
        .max()
        .unwrap_or_default();
    let mut lines = String::new();
    if args.dry_run {
        lines.push_str("dry run: nothing was written\n");
    }
    for outcome in &outcomes {
        lines.push_str(&format!(
            "{:width$}  {}  ({})",
            outcome.action.word(),
            outcome.path.display(),
            outcome.harness
        ));
        if let Some(because) = &outcome.because {
            lines.push_str(&format!(" — {because}"));
        }
        lines.push('\n');
    }
    write_out(&lines)?;
    failures(&outcomes).and(refused)
}

/// Keeps what was asked about Claude Code's hooks for the next plain `init`.
/// Codex's are never installed by one, so there is nothing to keep.
fn remember_hooks(harness: hook::Harness, wanted: bool, dry_run: bool) -> Result<()> {
    match config::path() {
        Some(path) if harness == hook::Harness::Claude && !dry_run => {
            config::allow_hooks(&path, wanted)
        }
        _ => Ok(()),
    }
}

/// Adds the hooks or takes them out (ADR-0013). Asked for neither, it adds
/// Claude Code's where there is a Claude Code, unless they were refused here
/// before.
///
/// They run this very binary by its full path, because a harness's `PATH` is
/// not a shell's and a hook that cannot be found is one nobody hears from.
fn change_hooks(home: &std::path::Path, args: &InitArgs) -> Result<Option<settings::Installed>> {
    if let Some(harness) = args.no_hooks {
        let path = settings::path(harness, home);
        // First, so that a removal that fails is still a refusal.
        remember_hooks(harness, false, args.dry_run)?;
        let removed = settings::remove(harness, &path, args.dry_run)?;
        if harness == hook::Harness::Claude && removed.action == skill::Action::Removed {
            warn("a session that is open now may have been told to rely on the hooks: tell it to run \
                 its own `saneha wait`, or start a new one");
        }
        return Ok(Some(removed));
    }
    let harness = args.hooks.unwrap_or(hook::Harness::Claude);
    let path = settings::path(harness, home);
    if args.hooks.is_none() {
        if !path.parent().is_some_and(std::path::Path::is_dir) {
            return Ok(None);
        }
        if config::load()?.hooks == Some(false) {
            warn("the hooks were left out, as --no-hooks asked; --hooks puts them back");
            return Ok(None);
        }
    }
    let binary = std::env::current_exe().context("could not work out where this binary is")?;
    let command = binary
        .to_str()
        .ok_or_else(|| anyhow!("{} cannot be written in JSON", binary.display()))?;
    let installed = settings::install(harness, &path, command, args.dry_run)?;
    if args.hooks.is_some() {
        remember_hooks(harness, true, args.dry_run)?;
    }
    if settings::is_a_build(&binary) {
        warn(&format!(
            "the hooks run {command}, which is a Cargo build: the next build there changes what \
             every session runs. Install the binary and run `init` with that one"
        ));
    }
    if harness == hook::Harness::Codex && installed.action != skill::Action::UpToDate {
        warn(
            "Codex runs none of these until you approve them: it asks the next time it starts, \
             and again whenever they change",
        );
    }
    Ok(Some(installed))
}

/// The exit code an install earns: an error naming how many did not land, so
/// that `--json` and the printed table agree about whether the run worked.
fn failures(outcomes: &[skill::Outcome]) -> Result<()> {
    let failed = outcomes
        .iter()
        .filter(|outcome| outcome.action == skill::Action::Failed)
        .count();
    if failed > 0 {
        return Err(anyhow!("{} could not be written", plural(failed, "skill")));
    }
    Ok(())
}

fn serve(args: ServeArgs) -> Result<()> {
    let database = args.db.unwrap_or_else(server::default_database_path);
    let store = Arc::new(Store::open(&database)?);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;

    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(&args.bind)
            .await
            .with_context(|| format!("could not listen on {}", args.bind))?;
        let address = listener
            .local_addr()
            .context("could not read the address the server is listening on")?;

        say(&format!("saneha is serving on http://{address}"))?;
        say(&format!("database: {}", database.display()))?;
        if let Some(days) = args.close_quiet_after {
            say(&format!(
                "closing channels quiet for {days} day(s), checked hourly"
            ))?;
        }
        if address.ip().is_unspecified() {
            // http://0.0.0.0:7343 is not an address anything can connect to.
            say(&format!(
                "listening on every interface; point subcommands at a host that reaches \
                 this one, as {URL_ENV}=http://<host>:{}",
                address.port()
            ))?;
        } else {
            say(&format!(
                "point subcommands at it with: export {URL_ENV}=http://{address}"
            ))?;
        }

        server::run(
            listener,
            store,
            server::Options {
                close_quiet_after_days: args.close_quiet_after,
                overdue_after_minutes: args.overdue_after,
            },
        )
        .await
    })
}

fn new(args: NewArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    let channel = remote.create_channel(args.name.as_deref(), args.purpose.as_deref())?;
    if args.json {
        say(&serde_json::to_string_pretty(&channel)?)
    } else {
        say(&channel.name)
    }
}

/// Every channel, with the newest message id in each, and — when `--as` or
/// `SANEHA_AS` names somebody — how much of each that identity has not read.
///
/// `list` has no participant behind it: it does not join, and asking as
/// somebody who has joined nothing is a listing with no unread column filled
/// in rather than an error. So the identity is only taken when it was given,
/// never derived from the project and the harness.
fn list(args: ListArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    let identity = given_identity(me)?;
    let channels = remote.list_channels(identity.as_deref())?;
    if args.json {
        // Never filtered. This is the machine's view, and a listing that
        // quietly left channels out would be a worse answer than a long one.
        return say(&serde_json::to_string_pretty(&crate::api::ChannelList {
            channels,
        })?);
    }
    write_out(&channel_table(&channels, identity.is_some(), args.all))
}

/// The identity `--as` or `SANEHA_AS` names on this host, and `None` when
/// neither did.
fn given_identity(me: &IdentityArgs) -> Result<Option<String>> {
    let Some(name) = trimmed(me.as_name.as_deref()) else {
        return Ok(None);
    };
    store::validate_participant_name(&name)?;
    let host = identity::host(store::HOST.max);
    store::validate_host(&host)?;
    Ok(Some(store::identity_of(&name, &host)))
}

/// Who this command is: the identity a join would claim, worked out the same
/// way wherever it is asked for. `send` and `read` act as a participant, so
/// they have to arrive at the identity `join` was granted rather than at one
/// of their own.
#[derive(Clone)]
struct Caller {
    name: String,
    host: String,
    harness: String,
    /// True when `--harness` said which, rather than the environment.
    harness_given: bool,
    /// True when `--as` or `SANEHA_AS` said the name, rather than it being
    /// derived from the project and the harness. A name that was given needs
    /// no advice about naming.
    name_given: bool,
}

impl Caller {
    fn identity(&self) -> String {
        store::identity_of(&self.name, &self.host)
    }
}

/// The identity behind this command: `--as`, else `SANEHA_AS`, else the
/// project and the harness, on this host.
fn caller(me: &IdentityArgs) -> Result<Caller> {
    let given_harness = trimmed(me.harness.as_deref());
    let given_name = trimmed(me.as_name.as_deref());
    let harness = match &given_harness {
        Some(given) => {
            store::validate_harness(given)?;
            given.clone()
        }
        None => match identity::detect_harness() {
            Ok(Some(marker)) => marker.id.to_string(),
            Err(identity::Undecided) if given_name.is_none() => {
                return Err(anyhow!(
                    "this environment has the marks of more than one harness, and which of them \
                     is running this cannot be told; a guess could act as another agent, so say \
                     who you are with --as NAME"
                ));
            }
            _ => identity::UNKNOWN_HARNESS.to_string(),
        },
    };

    let host = identity::host(store::HOST.max);
    store::validate_host(&host)?;

    let name = match &given_name {
        Some(given) => given.clone(),
        None => identity::derived_name(
            &identity::project_basename(),
            &harness,
            store::PARTICIPANT_NAME.max,
        ),
    };
    store::validate_participant_name(&name)?;

    Ok(Caller {
        name,
        host,
        harness,
        harness_given: given_harness.is_some(),
        name_given: given_name.is_some(),
    })
}

/// How many times a join looks again after finding that the participant it
/// reasoned about is not the one the server has.
const JOIN_ATTEMPTS: usize = 2;

/// Joins a channel: work out who this is, ask the server whether that identity
/// is already held by a session still running here, and join accordingly.
///
/// The liveness question is the client's to answer, and only this client's: the
/// server cannot reach across the network to ask whether a process on another
/// host is still there. So `join` probes first
/// (`GET /channels/{channel}/participants/{identity}`) and sends its verdict
/// with the join. One extra round trip buys a server that never guesses.
///
/// The probe and the join are two requests, so the participant can change
/// hands in between. The request carries what the probe saw, the server
/// refuses a join whose view has gone stale, and this looks again once.
fn join(args: JoinArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;

    let caller = caller(me)?;
    let Caller {
        mut name,
        host,
        harness,
        harness_given,
        name_given,
    } = caller.clone();

    let cwd = std::env::current_dir()
        .context("could not read the working directory to record with the join")?
        .to_string_lossy()
        .into_owned();
    let session_id = identity::session_id(&harness);
    let pid = identity::pid(&harness);
    let pid_started_at = pid.and_then(identity::process_start);

    // A session already in this channel under the name it was granted joins
    // again as that name, rather than deriving one it does not hold and being
    // granted a third (ADR-0010). A listing that fails is left to the probe
    // below, which says why in the words every join has always used.
    if !name_given {
        if let Some(mine) = session_id.as_deref() {
            if let Ok(participants) = remote.list_participants(&args.channel) {
                if let Some(me) = participants
                    .iter()
                    .find(|p| p.host == host && p.session_id.as_deref() == Some(mine))
                {
                    name = me.name.clone();
                }
            }
        }
    }

    let wanted = store::identity_of(&name, &host);
    let mut held = None;
    let mut granted = None;
    let mut stale = String::new();

    for _ in 0..JOIN_ATTEMPTS {
        held = remote.participant(&args.channel, &wanted)?;
        let request = JoinRequest {
            name: name.clone(),
            host: host.clone(),
            harness: harness.clone(),
            key: None,
            session_id: session_id.clone(),
            pid,
            pid_started_at: pid_started_at.clone(),
            cwd: Some(cwd.clone()),
            madari_pane: None,
            // Under a derived name, a participant another harness joined is
            // never this one coming back, running or not: the name no longer
            // carries the harness (ADR-0010), so it is kept apart the way a
            // live one is. A name that was given is the caller's to reuse.
            same_host_session_live: held.as_ref().is_some_and(|held| {
                (!name_given && held.harness != harness)
                    || session_is_live(held, session_id.as_deref())
            }),
            held_session_id: held.as_ref().and_then(|held| held.session_id.clone()),
        };
        match remote.join(&args.channel, &request)? {
            JoinAnswer::Granted(joined) => {
                granted = Some(joined);
                break;
            }
            JoinAnswer::Stale(message) => stale = message,
        }
    }
    let Some(joined) = granted else {
        return Err(anyhow!(stale));
    };

    if args.json {
        say(&serde_json::to_string_pretty(&joined)?)?;
    } else {
        say(&joined.identity)?;
    }

    if joined.suffixed {
        let holder = held.as_ref().map_or(wanted.as_str(), |held| &held.identity);
        match held.as_ref().filter(|held| held.harness != harness) {
            Some(other) => warn(&format!(
                "{holder} was joined under {}, not {harness}; joined as {} instead",
                other.harness, joined.identity
            )),
            None => {
                let pid = held
                    .as_ref()
                    .and_then(|held| held.pid)
                    .map(|pid| pid.to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                warn(&format!(
                    "{holder} is held by a harness session still running on this host \
                     (pid {pid}); joined as {} instead",
                    joined.identity
                ));
            }
        }
    }
    // A resume of a participant some other session left behind hands this
    // one that participant's read cursor, and whatever it had read is no
    // longer unread here. That is ADR-0005's hazard; it is allowed, since a
    // join is the explicit act and the only way back in for a harness with no
    // session id, but it is not silent (ADR-0010).
    if let Some(held) = held
        .as_ref()
        .filter(|held| joined.resumed && held.session_id.is_some() && held.session_id != session_id)
    {
        warn(&format!(
            "resumed {}, which another session left, at read cursor {}; what it had read is \
             not unread for you — saneha read {} --all prints the whole transcript",
            held.identity, joined.participant.read_cursor, args.channel
        ));
    }
    say_if_behind(&remote);

    // Only a derived name is worth explaining. A name that was given is the
    // one that was asked for, and a person at a shell has no harness to name,
    // so the advice below would be noise (issue #46).
    if !name_given && !harness_given && harness == identity::UNKNOWN_HARNESS {
        warn(&format!(
            "no harness was recognised, so this joined as {}; a second session on this host \
             under the same name resumes this participant rather than being told apart from it \
             — agents should pass --harness ID, or name yourself with --as NAME",
            joined.identity
        ));
    }
    say_if_unread(&remote, &args.channel, caller, move |_| {
        Some(joined.participant)
    });
    Ok(())
}

/// Whether the participant already holding an identity is a harness session
/// still running here.
///
/// The host is not compared: an identity carries its host, so anyone holding
/// this identity is on this host by construction. A participant with no
/// recorded session id, or one recorded under the session asking, is this same
/// participant coming back, which is a resume and not a collision. Neither is
/// a recorded process that has since finished, or a pid that is alive but
/// started at some other time, which is the number handed on to something
/// else.
fn session_is_live(held: &Participant, mine: Option<&str>) -> bool {
    match held.session_id.as_deref() {
        Some(theirs) if Some(theirs) != mine => held
            .pid
            .is_some_and(|pid| identity::still_running(pid, held.pid_started_at.as_deref())),
        _ => false,
    }
}

/// The identity a verb acts as, and why (ADR-0010).
///
/// A name that was given is the answer. Otherwise the harness session is: the
/// participant in this channel carrying this session's id is this session,
/// whatever name `join` granted it, so a bare `saneha read` after a join that
/// was granted `-1148` reads as `-1148` and not as whoever holds the name the
/// CLI would have derived. That is the `fond-ivory` mistake, and the CLI keeps
/// nothing between commands that could have prevented it; the server already
/// had the session id.
///
/// With a session id and no participant carrying it, this session has not
/// joined. The derived name may still be in the channel, held by another
/// session, running or finished; acting as it would read that participant's
/// messages and move its cursor, so it is refused rather than guessed at. A
/// harness that publishes no session id has nothing to compare, and gets the
/// derived name as it always has.
fn acting_as(channel: &str, caller: &Caller, participants: &[Participant]) -> Result<String> {
    let derived = caller.identity();
    if caller.name_given {
        return Ok(derived);
    }
    let Some(mine) = identity::session_id(&caller.harness) else {
        return Ok(derived);
    };
    if let Some(me) = participants
        .iter()
        .find(|p| p.host == caller.host && p.session_id.as_deref() == Some(mine.as_str()))
    {
        return Ok(me.identity.clone());
    }
    if participants.iter().any(|p| p.identity == derived) {
        return Err(anyhow!(
            "this session has not joined {channel:?}: {derived} is another session's \
             participant, and acting as it would read its messages and move its read cursor; \
             join it first: saneha join {channel}"
        ));
    }
    Ok(derived)
}

/// Whether [`acting_as`] needs the roster to answer. Only a session that can
/// be looked up does: a given name is its own answer, and a harness with no
/// session id is answered by the name alone.
fn looks_itself_up(caller: &Caller) -> bool {
    !caller.name_given && identity::session_id(&caller.harness).is_some()
}

/// [`acting_as`] for a verb that does not otherwise list the participants,
/// which only pays for the listing when there is a session to look up.
fn acting_as_fetched(remote: &Remote, channel: &str, caller: &Caller) -> Result<String> {
    if !looks_itself_up(caller) {
        return Ok(caller.identity());
    }
    let participants = remote.list_participants(channel)?;
    acting_as(channel, caller, &participants)
}

fn participants(args: ParticipantsArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    let ParticipantList {
        participants,
        overdue,
    } = remote.participant_list(&args.channel)?;
    // Listing needs no identity, so one that cannot be worked out costs the
    // notice and not the listing.
    let mine = caller(me).ok().and_then(|caller| {
        let mine = own_row(&args.channel, &caller, &participants)?;
        Some((caller, mine))
    });
    if args.json {
        say(&serde_json::to_string_pretty(&ParticipantList {
            participants,
            overdue,
        })?)?;
    } else {
        let mut table = participant_table(&args.channel, &participants);
        table.push_str(&overdue_lines(&overdue));
        write_out(&table)?;
    }
    if let Some((caller, mine)) = mine {
        say_if_unread(&remote, &args.channel, caller, move |_| Some(mine));
    }
    Ok(())
}

/// The marker that says the body is on standard input, so a multi-line
/// markdown body does not have to survive a shell's quoting.
const BODY_FROM_STDIN: &str = "-";

/// Writes one message. Who it is addressed to is the server's to work out: it
/// holds the participants, and it refuses the whole send if a mention names
/// nobody, so nothing here has to guess.
///
/// `--file` is uploaded first, in the order it was given, and the message
/// carries the ids that came back. Upload before send, because a message
/// naming an attachment that does not exist yet would be a message the server
/// has to refuse; the other way round, a send that fails leaves files nothing
/// carries, and the server sweeps those up within the hour.
fn send(args: SendArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    let caller = caller(me)?;
    let body = message_body(&args.body)?;
    // Before the uploads: a send refused for acting as somebody else should
    // not leave files behind for the sweep.
    let from = acting_as_fetched(&remote, &args.channel, &caller)?;

    let mut attachments = Vec::with_capacity(args.file.len());
    for file in &args.file {
        attachments.push(remote.upload_attachment(&args.channel, file)?.id);
    }

    let message = remote.send_message(
        &args.channel,
        &NewMessage {
            from,
            body,
            to: args.to,
            attachments,
            // One key per `saneha send`, so the request behind it can be
            // made again: a signal landing on the answer costs a round trip
            // rather than putting the message in the transcript twice (issue
            // #38). It is minted here rather than inside `Remote`, because
            // which requests are one message is this invocation's to say.
            key: Some(crate::api::mint_id()),
        },
    )?;

    if args.json {
        say(&serde_json::to_string_pretty(&message)?)?;
    } else {
        // Only the id, so `ID=$(saneha send ...)` is safe.
        say(&message.id.to_string())?;
    }

    // Asked after the send rather than taken from the listing before it: the
    // uploads sit between the two, and a sender that was caught up has just
    // had its cursor carried to its own message, which ends this here.
    let channel = args.channel.clone();
    say_if_unread(&remote, &args.channel, caller, move |remote| {
        let me = remote
            .participant(&channel, message.from.as_deref()?)
            .ok()??;
        (me.read_cursor < message.id).then_some(me)
    });
    Ok(())
}

/// The body as it was given: the words joined with single spaces, or standard
/// input when the body is a single `-`.
///
/// The cap is checked here as well as by the server. A body larger than a
/// message can hold is not worth a round trip, and one large enough for the
/// server to refuse before it has read the JSON would come back in the
/// framework's words rather than in saneha's.
fn message_body(words: &[String]) -> Result<String> {
    use std::io::Read;

    let body = if words.len() == 1 && words[0] == BODY_FROM_STDIN {
        let mut body = String::new();
        std::io::stdin()
            .read_to_string(&mut body)
            .context("could not read the message body from standard input")?;
        // A heredoc ends in a newline that is not part of what was written.
        body.trim_end().to_string()
    } else {
        words.join(" ")
    };

    if body.len() > crate::api::MAX_BODY {
        return Err(anyhow!(crate::api::body_too_large(body.len())));
    }
    Ok(body)
}

/// Reads a channel. By default that is the unread messages, and reading them
/// is what advances the read cursor; `--all` and `--since` are history reads
/// and move nothing (ADR-0004).
///
/// The fetch and the advance are two requests on purpose: `wait` will reuse
/// the fetch, and waiting never moves a cursor.
///
/// The order is fetch, print, then advance, and the cursor lands on the last
/// message that actually reached the reader. `saneha read brisk-otter | head`
/// closes the pipe part-way through, and a cursor moved before that would
/// leave everything after the first message neither seen nor unread.
/// Advancing last means the worst a crash, or a reader walking away, can cost
/// is reading something twice.
fn read(args: ReadArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    let caller = caller(me)?;

    // One request answers three questions: does the channel exist, is this
    // caller in it, and how far has it read.
    let participants = remote.list_participants(&args.channel)?;
    let identity = acting_as(&args.channel, &caller, &participants)?;
    let me = participants
        .iter()
        .find(|participant| participant.identity == identity)
        .ok_or_else(|| anyhow!(crate::api::not_a_participant(&args.channel, &identity)))?;

    let (after, advance) = match (args.all, args.since) {
        (true, _) => (0, false),
        (false, Some(since)) => (since, false),
        (false, None) => (me.read_cursor, true),
    };

    let messages = remote.messages_after(&args.channel, after)?;
    let delivered = if args.json {
        // An array is all or nothing: half of one is not JSON.
        let printed = deliver(&format!("{}\n", serde_json::to_string_pretty(&messages)?))?;
        match printed {
            Printed::Delivered => messages.last().map(|last| last.id),
            Printed::ReaderGone => None,
        }
    } else {
        // Nothing unread prints nothing at all, so a skill can run this on a
        // loop and say something only when there is something to say.
        transcript(&messages, &participants, deliver)?
    };

    if advance {
        if let Some(last) = delivered {
            remote.set_read_cursor(&args.channel, &identity, last)?;
        }
    }
    Ok(())
}

/// Downloads one attachment by id.
///
/// It goes to `--out`, or to the name it was attached under, in the working
/// directory. An existing file is never written over unless `--force` says so:
/// a handoff document fetched twice must not quietly replace the copy that was
/// already worked on.
///
/// Every byte lands in a file beside the destination, and the destination
/// itself is not touched until they have all arrived. So whatever stops a
/// fetch — the server, the network, or a Ctrl-C in this terminal — the path
/// asked for holds either the file that was there before or the whole
/// attachment, never half of either and never an empty file standing in for
/// one.
///
/// The last step is what says whether the name was free. Without `--force` it
/// is a hard link, which fails if anything is there and is the refusal itself;
/// with `--force` it is a rename, which replaces whatever is there in one step
/// and only once there is something to replace it with.
fn fetch(args: FetchArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    // The answer carries the name the file was attached under and leaves the
    // body unread, so the destination is known, and can be refused, before any
    // of the 25 MiB is pulled down.
    let fetched = remote.fetch_attachment(&args.channel, &args.id)?;

    let destination = match &args.out {
        Some(out) => out.clone(),
        None => PathBuf::from(&fetched.filename),
    };
    let shown = destination.display().to_string();
    // Not the answer, only the early one: the link below is what actually
    // decides, so two fetches racing for one name cannot both win.
    if !args.force && destination.exists() {
        return Err(anyhow!(taken(&shown)));
    }

    let landing = beside(&destination);
    let written = write_beside(fetched, &landing).and_then(|size| {
        put(&landing, &destination, args.force)?;
        Ok(size)
    });

    let size = match written {
        Ok(size) => size,
        Err(err) => {
            // What did arrive goes with the failure: nothing is left behind
            // for a person to wonder about, and the next attempt starts clean.
            let _ = std::fs::remove_file(&landing);
            return Err(err);
        }
    };
    say(&format!("{shown}  {}", human_size(size)))?;

    // A fetch needs no identity either, so none is not a failure.
    if let Ok(caller) = caller(me) {
        let (channel, asking) = (args.channel.clone(), caller.clone());
        say_if_unread(&remote, &args.channel, caller, move |remote| {
            own_row(&channel, &asking, &remote.list_participants(&channel).ok()?)
        });
    }
    Ok(())
}

/// Puts the downloaded file in place.
///
/// A hard link is how a name is taken and refused in one step: it fails with
/// `AlreadyExists` if anything holds the name, so nothing has to be created
/// first to reserve it and there is no window for two fetches to both think
/// the name is theirs. `--force` renames instead, which replaces what is there
/// in one step, and only once there is a whole file to replace it with. Both
/// paths are in the same directory, so both are within one filesystem.
fn put(landing: &std::path::Path, destination: &std::path::Path, force: bool) -> Result<()> {
    let shown = destination.display().to_string();
    if force {
        return std::fs::rename(landing, destination)
            .with_context(|| format!("could not put the attachment in place as {shown}"));
    }

    std::fs::hard_link(landing, destination).map_err(|err| match err.kind() {
        std::io::ErrorKind::AlreadyExists => anyhow!(taken(&shown)),
        _ => anyhow::Error::new(err).context(format!("could not write {shown}")),
    })?;
    // The destination and the landing file are one file under two names now,
    // so removing the second leaves the first whole.
    let _ = std::fs::remove_file(landing);
    Ok(())
}

/// What a fetch says when the name it would write is taken.
fn taken(shown: &str) -> String {
    format!(
        "{shown} is already there; write it somewhere else with --out, \
         or replace it with --force"
    )
}

/// Where the bytes land before they are put in place: a hidden name in the
/// same directory, so the link or the rename that follows is within one
/// filesystem and therefore the one step it has to be.
fn beside(destination: &std::path::Path) -> PathBuf {
    use rand::RngExt;

    let name = destination
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "attachment".to_string());
    let tag: u32 = rand::rng().random();
    let landing = format!(".{name}.{tag:08x}.part");
    match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(landing),
        _ => PathBuf::from(landing),
    }
}

/// Writes the attachment into `landing`, and answers with how much of it there
/// was.
fn write_beside(fetched: crate::client::Fetched, landing: &std::path::Path) -> Result<u64> {
    let shown = landing.display().to_string();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(landing)
        .with_context(|| format!("could not write {shown}"))?;
    let size = fetched.write_to(&mut file)?;
    // On the disk before it is put in place, so what the rename publishes is
    // the whole file and not the promise of one.
    file.sync_all()
        .with_context(|| format!("could not write {shown}"))?;
    Ok(size)
}

/// The timeout elapsed and there was nothing to print.
const NOTHING_ARRIVED: u8 = 3;

/// The channel is closed, so there is nothing more to wait for.
const CHANNEL_CLOSED: u8 = 4;

/// How long the server may go on being unreachable, or stopping, before a wait
/// gives up on it and says so. Long enough to sit out a restart, short enough
/// that a skill waiting on a server that is never coming back finds out.
const RETRY_BUDGET: Duration = Duration::from_secs(30);

/// How long a wait leaves the server alone after the first failed attempt,
/// and the longest it will leave it alone after any of them. The gap doubles
/// in between, so a server that is restarting is asked a handful of times
/// rather than continuously.
const FIRST_BACKOFF: Duration = Duration::from_millis(250);
const LONGEST_BACKOFF: Duration = Duration::from_secs(2);

/// Blocks until this participant has something unread, the channel closes, or
/// the timeout elapses, and prints what arrived exactly as `read` prints it.
///
/// Nothing here advances a read cursor. A wait says what is there; a `read` is
/// what takes it. That is the whole point of the verb: a skill waits in the
/// background, and when the wait exits, reads, replies, and waits again.
///
/// One command, many requests. The server holds a request open for at most a
/// minute so nothing in the middle of the network mistakes a wait for a dead
/// connection, and answers `204` when that minute passes with nothing to say;
/// this asks again until its own `--timeout`. A server that is stopping, or
/// one that is not there at all, is the same kind of answer: worth asking
/// again, for [`RETRY_BUDGET`], before it becomes an error.
fn wait(args: WaitArgs, me: &IdentityArgs) -> Result<ExitCode> {
    let remote = Remote::from_env()?;
    let caller = caller(me)?;

    // The same one request `read` makes, for the same three answers: the
    // channel is there, this caller is in it, and here is the roster that
    // recipients are printed short against.
    let participants = remote.list_participants(&args.channel)?;
    let identity = acting_as(&args.channel, &caller, &participants)?;
    if !participants
        .iter()
        .any(|participant| participant.identity == identity)
    {
        return Err(anyhow!(crate::api::not_a_participant(
            &args.channel,
            &identity
        )));
    }

    let deadline = Instant::now() + Duration::from_secs(args.timeout);
    let hold = args.hold.unwrap_or(MAX_HOLD).clamp(1, MAX_HOLD);
    // When the server stopped answering, and the last thing it said.
    let mut trouble: Option<(Instant, String)> = None;
    let mut backoff = FIRST_BACKOFF;

    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return match trouble {
                // A timeout that ran out while nobody was answering is the
                // server being away, which is worth an error and the words to
                // go with it, not a quiet "nothing arrived".
                Some((_, said)) => Err(anyhow!(said)),
                None => Ok(ExitCode::from(NOTHING_ARRIVED)),
            };
        }
        // Never hold longer than there is left to wait. The server counts in
        // whole seconds and will not take a hold of none, so the last one is
        // a second rather than nothing at all.
        let hold = hold.min(left.as_secs().max(1));

        match remote.wait(&args.channel, &identity, args.mentions, hold)? {
            Waiting::Arrived {
                messages,
                channel_state,
            } => {
                if args.json {
                    // An array is all or nothing: half of one is not JSON.
                    deliver(&format!("{}\n", serde_json::to_string_pretty(&messages)?))?;
                } else {
                    let _ = transcript(&messages, &participants, deliver)?;
                }
                return Ok(match channel_state {
                    // Whatever had arrived was printed first: a closed channel
                    // is the end of the transcript, not a reason to drop it.
                    ChannelState::Closed => ExitCode::from(CHANNEL_CLOSED),
                    ChannelState::Open => ExitCode::SUCCESS,
                });
            }
            // The hold elapsed. Nothing is wrong, and nothing has been
            // printed: ask again.
            Waiting::Nothing => {
                trouble = None;
                backoff = FIRST_BACKOFF;
            }
            // The channel was deleted while this was held open. There is
            // nothing to wait for and nothing to read, so it ends now rather
            // than asking again until the timeout.
            Waiting::Gone => {
                return Err(anyhow!(
                    "the channel {} no longer exists; it was deleted while this wait was open",
                    args.channel
                ))
            }
            Waiting::Later(message) => {
                let since = trouble
                    .as_ref()
                    .map_or_else(Instant::now, |(since, _)| *since);
                if since.elapsed() >= RETRY_BUDGET {
                    return Err(anyhow!(message));
                }
                trouble = Some((since, message));
                std::thread::sleep(backoff.min(left));
                backoff = (backoff * 2).min(LONGEST_BACKOFF);
            }
        }
    }
}

/// Declares this participant away.
///
/// The server does the deciding: it refuses a caller that has not joined, and
/// it answers the same way whether this leave was the one that landed or the
/// second of two. What is printed says which, because a skill running this in
/// a cleanup step should be able to tell "I have just left" from "I had
/// already left" without parsing a transcript.
fn leave(args: LeaveArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    let caller = caller(me)?;
    let identity = acting_as_fetched(&remote, &args.channel, &caller)?;
    let left = remote.leave(&args.channel, &identity)?;

    if args.json {
        say(&serde_json::to_string_pretty(&left)?)?;
    } else {
        say(&leave_line(&left))?;
    }
    // Leaving is the last moment this session is sure to be looking, so what
    // it never read is worth saying then. Only by the leave that landed: the
    // second of two has nothing to add to the first.
    if left.left {
        say_if_unread(&remote, &args.channel, caller, move |_| {
            Some(left.participant)
        });
    }
    Ok(())
}

/// What `leave` says it did.
fn leave_line(left: &Left) -> String {
    let channel = &left.channel;
    match (left.left, left.channel_state) {
        (true, _) => format!("{} left {channel}", left.identity),
        // A closed channel takes no more messages, and a leave is one, so
        // there was nothing to write and nothing to change.
        (false, ChannelState::Closed) => {
            format!("{channel} is closed, so there is nothing to leave")
        }
        (false, ChannelState::Open) => {
            format!("{} was already away in {channel}", left.identity)
        }
    }
}

/// Closes a channel.
///
/// The identity is worked out the way every other verb works it out, but it is
/// not looked up: the scope says any participant or a person may close, so a
/// caller that never joined closes just the same and is recorded in the
/// transcript by name.
fn close(args: CloseArgs, me: &IdentityArgs) -> Result<()> {
    let remote = Remote::from_env()?;
    let caller = caller(me)?;
    // A session that has joined closes under the name it was granted. One
    // that has not is not refused: the scope lets anybody close, and the name
    // is only what the transcript records.
    let identity =
        acting_as_fetched(&remote, &args.channel, &caller).unwrap_or_else(|_| caller.identity());
    let closed = remote.close_channel(&args.channel, &identity)?;

    if args.json {
        return say(&serde_json::to_string_pretty(&closed)?);
    }
    let channel = &closed.channel.name;
    if closed.closed {
        say(&format!("{channel} is now closed"))
    } else {
        say(&format!("{channel} was already closed"))
    }
}

/// Deletes a channel, once it has been said twice.
///
/// Without `--yes` this asks the server what is there, prints it, and removes
/// nothing: "everything" is not a number, and a person about to lose a
/// transcript should see how much of one it is. The exit code is 1, because
/// the command was asked to delete a channel and did not.
fn delete(args: DeleteArgs) -> Result<()> {
    let remote = Remote::from_env()?;

    if !args.yes {
        let detail = remote.channel_detail(&args.channel)?;
        if args.json {
            say(&serde_json::to_string_pretty(&detail)?)?;
        } else {
            say(&format!(
                "{}  {}\n{}",
                detail.channel.name,
                detail.channel.state.as_str(),
                counts_line(&detail.counts)
            ))?;
        }
        return Err(anyhow!(crate::api::delete_needs_confirmation(
            &args.channel
        )));
    }

    let removed = remote.delete_channel(&args.channel)?;
    if args.json {
        return say(&serde_json::to_string_pretty(&removed)?);
    }
    say(&format!(
        "deleted {}: {}",
        removed.channel,
        counts_line(&removed.counts)
    ))
}

/// What a channel holds, in one line: the same sentence before a delete and
/// after it, so what was promised and what went are read side by side.
fn counts_line(counts: &ChannelCounts) -> String {
    let attachments = if counts.attachments == 0 {
        "no attachments".to_string()
    } else {
        format!(
            "{} ({})",
            plural(counts.attachments, "attachment"),
            human_size(counts.attachment_bytes)
        )
    };
    format!(
        "{}, {}, {attachments}",
        plural(counts.participants, "participant"),
        plural(counts.messages, "message"),
    )
}

/// A count and the word for it, singular when there is one of them.
fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        format!("1 {word}")
    } else {
        format!("{count} {word}s")
    }
}

/// An argument or environment variable that is there and says something.
fn trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Whether what was printed reached the reader.
///
/// It is not the same question as whether the command failed. A closed pipe is
/// a success for `saneha list | head`, and it must not be one for `saneha read
/// | head`: nothing that was not delivered may be marked as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Printed {
    Delivered,
    /// The reader walked away part-way through, or before this started.
    ReaderGone,
}

/// Everything printed goes through here. A closed pipe (`saneha list | head`)
/// is the reader walking away, not a failure: Rust does not restore the
/// default SIGPIPE, so writing to one is an error the process must swallow
/// rather than a signal that ends it.
fn write_out(text: &str) -> Result<()> {
    deliver(text).map(|_| ())
}

/// The same write, with the answer to whether it arrived. Only `read` needs
/// that answer, and it needs it before it can say anything has been read.
fn deliver(text: &str) -> Result<Printed> {
    use std::io::Write;

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let written = write!(out, "{text}").and_then(|()| out.flush());
    match written {
        Ok(()) => Ok(Printed::Delivered),
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(Printed::ReaderGone),
        Err(err) => Err(anyhow::Error::new(err).context("could not write to standard output")),
    }
}

/// One line on standard output.
fn say(line: &str) -> Result<()> {
    write_out(&format!("{line}\n"))
}

/// What to say about a server whose skill is not the one this build carries.
///
/// Two digests differing proves the two builds differ. It does **not** prove
/// which is older, and this repository produces the other direction every
/// time: a skill change and the deploy that ships it are separate pull
/// requests, so between them anybody who has built from `main` is ahead of the
/// server. Telling that person to update their binary would be telling them to
/// do nothing, on every join, until the deploy lands. So the message says what
/// is proven and hands the question to the person, who can answer it.
///
/// A server reporting no digest at all says nothing, on purpose. It predates
/// the field, so it is provably the older of the two — which means the skill
/// this binary carries is the newer one and whoever follows it is fine. There
/// is nothing to tell an agent, and saying it on every join until the next
/// deploy would put noise exactly where a real warning goes.
fn different_skill(theirs: Option<&str>, mine: &str) -> Option<&'static str> {
    match theirs {
        Some(theirs) if theirs != mine => Some(
            "this binary and the server were built from different saneha skills, so one of the \
             two is behind; this cannot tell which, so tell the person, who can",
        ),
        _ => None,
    }
}

/// A version as three numbers, or nothing when it is not one.
///
/// Anything after the patch number is dropped, so `0.3.0-rc1` sorts as `0.3.0`
/// rather than refusing to sort at all. That is wrong in the direction that
/// says nothing: a release candidate and its release compare equal and neither
/// is reported as behind the other.
fn numbers(version: &str) -> Option<(u64, u64, u64)> {
    let version = version.trim();
    let version = version.split(['-', '+']).next()?;
    let mut parts = version.split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let three = (next()?, next()?, next()?);
    // A fourth part is not a version this knows how to read.
    if parts.next().is_some() {
        return None;
    }
    Some(three)
}

/// What to say when the server is running a saneha newer than this one.
///
/// Since [ADR-0008] a version is what is deployed, so a server reporting a
/// higher one is a release this machine has not installed — which is the one
/// direction worth saying, because it is the only one the person reading it
/// can act on. The other direction is the ordinary state of things between a
/// merge and the deploy that ships it, and saying it would be telling somebody
/// to do nothing.
///
/// This is also what resolves [`different_skill`]'s admission that it cannot
/// tell which of the two is behind. When the versions can be compared they
/// answer exactly that, so the caller prefers this message and drops the other
/// rather than printing a vaguer sentence beside a precise one.
///
/// Nothing is said when either version cannot be read as three numbers. A join
/// is not the place to be pedantic about a string that was only ever meant for
/// a person to read.
///
/// What this cannot do is tell a machine that is behind by more than itself.
/// It shipped in 0.4.0, so a binary older than that has no comparison to make
/// and joins in silence however far behind it is — seen happening, with a
/// 0.3.0 binary against the 0.4.0 server. Every machine needs one update
/// nothing told it about, and reports for itself after that. It is the floor
/// under this check rather than a fault in it, and `docs/deploy.md` says so
/// where somebody would meet it.
///
/// It names the release rather than a `cargo install`: since 0.4.0 a release
/// carries the executable, so updating needs no toolchain, and the lines that
/// fetch and check it live in one place, `docs/deploy.md`, rather than here too.
///
/// [ADR-0008]: ../docs/adr/0008-a-version-is-what-is-deployed.md
fn older_than_server(mine: &str, theirs: Option<&str>) -> Option<String> {
    let theirs = theirs?;
    if numbers(theirs)? <= numbers(mine)? {
        return None;
    }
    Some(format!(
        "the server is running saneha {theirs} and this binary is {mine}; update it from \
         the release, https://github.com/surdy/saneha/releases/tag/v{theirs} — \
         docs/deploy.md, \"Installing the binary on a laptop\", has the lines"
    ))
}

/// Says so, once, when the instructions an agent is about to follow are not
/// the ones this saneha was built with.
///
/// The two ways of being behind need different answers, so they are two
/// messages. An installed pointer that no longer matches the one this binary
/// would write is the ordinary one, and `saneha init` fixes it — and it is the
/// pointer that is behind, not the skill, which since [ADR-0006] lives only in
/// the binary and cannot be behind itself. A server built from another skill
/// is the one `init` cannot fix: on an old binary it reinstalls the old
/// pointer and reports `up to date`, which is the failure this exists to make
/// visible.
///
/// [ADR-0006]: ../docs/adr/0006-the-installed-skill-is-a-pointer.md
///
/// This hangs off `join` because a join is the first thing an agent does, and
/// the skill already teaches it to read what a join says on standard error.
/// None of it can fail a join, and a server that cannot be reached leaves that
/// half unasked while the local half is asked regardless, because that half
/// never needed the server.
fn say_if_behind(remote: &Remote) {
    if let Ok(health) = remote.health() {
        // The version first, and instead: when it says the server is newer,
        // it has answered the question the skill message says it cannot, and
        // two sentences about the same cause are worse than the precise one.
        if let Some(line) = older_than_server(env!("CARGO_PKG_VERSION"), health.version.as_deref())
        {
            warn(&line);
        } else if let Some(line) = different_skill(health.skill.as_deref(), skill::digest()) {
            warn(line);
        }
    }

    // Purely local, and a read: `install` with `dry_run` opens each installed
    // file and compares, writing nothing.
    let Some(home) = home() else {
        return;
    };
    let behind: Vec<String> = skill::install(&home, true)
        .into_iter()
        .filter(|outcome| matches!(outcome.action, skill::Action::Updated))
        .map(|outcome| outcome.harness.to_string())
        .collect();
    if !behind.is_empty() {
        warn(&format!(
            "the saneha pointer installed for {} is behind this binary; with the person's yes, since it also \
             adds Claude Code's hooks, run: saneha init",
            behind.join(" and ")
        ));
    }
}

/// What `init` did with the address it was given, for both output modes.
#[derive(Debug, serde::Serialize)]
struct SavedUrl {
    /// `saved`, or `dry run: would save`, said the way the pointer lines are.
    action: &'static str,
    path: PathBuf,
    url: String,
}

/// Saves the server address, when one was given.
///
/// Nothing to do without `--url`: `init` is run on its own to bring the
/// pointers up to date, and an address is not something to be cleared by
/// leaving a flag off.
///
/// What is saved goes through [`Remote::at`] first, so the scheme it adds to a
/// bare host is the scheme the file gets and every later verb agrees with it.
/// That alone accepts anything, since `at` builds a string rather than parsing
/// one, so the result is then parsed as a URI and required to have a host.
/// This is the one place where being wrong is durable — a typo in
/// `SANEHA_URL` is gone with the shell, a typo here is on the machine until
/// somebody finds it — which is what the extra check buys.
fn save_url(url: Option<&str>, dry_run: bool) -> Result<Option<SavedUrl>> {
    let Some(url) = url else {
        return Ok(None);
    };
    let url = url.trim();
    if url.is_empty() {
        return Err(anyhow!("--url was given nothing to point at"));
    }
    // Parsed from what was typed rather than from what `at` returns: `at`
    // strips a trailing slash before it looks for a scheme, so a lone
    // `http://` reaches it as `http:` and comes back as `http://http:`, which
    // parses and names a host and is nothing anybody meant.
    let candidate = if url.contains("://") {
        url.to_string()
    } else {
        format!("http://{url}")
    };
    let parsed = ureq::http::Uri::try_from(candidate.as_str())
        .map_err(|err| anyhow!("{url:?} is not a URL a verb could be pointed at: {err}"))?;
    if parsed.host().is_none_or(str::is_empty) {
        return Err(anyhow!("{url:?} names no host to reach"));
    }

    let checked = Remote::at(url)
        .with_context(|| format!("{url:?} is not somewhere a saneha server can be"))?;
    let url = checked.base_url().to_string();

    let path = config::path().ok_or_else(|| {
        anyhow!("neither XDG_CONFIG_HOME nor HOME is set, so there is nowhere to save the address")
    })?;

    if dry_run {
        return Ok(Some(SavedUrl {
            action: "dry run: would save",
            path,
            url,
        }));
    }

    config::set_url(&path, &url)?;
    Ok(Some(SavedUrl {
        action: "saved",
        path,
        url,
    }))
}

/// This user's home directory, or nothing when the environment does not say.
///
/// An empty `HOME` is no home: it would put every installed path under the
/// working directory, which is not where a harness looks for a skill.
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// One line on standard error, for something a person should know that is not
/// the answer. `saneha join` prints only the granted identity on standard
/// output, so anything explaining that identity goes here instead. A closed
/// standard error is not worth failing over.
fn warn(line: &str) {
    let _ = try_warn(line);
}

/// The same, answering whether it was written, for the caller that would
/// otherwise record having said it.
fn try_warn(line: &str) -> std::io::Result<()> {
    use std::io::Write;

    writeln!(std::io::stderr().lock(), "saneha: {line}")
}

/// Whether standard error goes nowhere. A script that ends a command in
/// `2>/dev/null` has been told nothing, though every write succeeded.
fn stderr_is_discarded() -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        use std::os::unix::fs::{FileTypeExt, MetadataExt};

        let device = |metadata: std::fs::Metadata| {
            (metadata.file_type().is_char_device()).then(|| metadata.rdev())
        };
        let stderr = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .and_then(|fd| std::fs::File::from(fd).metadata());
        match (stderr, std::fs::metadata("/dev/null")) {
            (Ok(stderr), Ok(null)) => device(stderr).is_some_and(|it| device(null) == Some(it)),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// How long a verb that has already done its work will wait to find out
/// whether anything is unread. The whole of the asking has to fit in it,
/// however many requests that takes.
const UNREAD_BUDGET: Duration = Duration::from_secs(2);

/// Says so, once, on standard error, when the caller of a verb that has just
/// succeeded has messages in that channel it has not read.
///
/// An agent that did not start its wait again hears nothing, however often it
/// uses the channel in other ways. This is the verbs it does run telling it.
///
/// `look` answers with the caller as a participant, from whatever the verb was
/// already told where that will do, or with nothing when there is nothing to
/// say. Every failure is silence, and the asking happens on a thread of its
/// own so that a slow server costs [`UNREAD_BUDGET`] and not the client's
/// timeout: the verb worked, and nothing here may change that.
///
/// One page of messages is all it asks for, however far behind the caller is:
/// paging through the rest would be slowest exactly when there is most to say.
///
/// Having said it, it leaves word for the harness's hooks, which would
/// otherwise say the same thing beside the same tool result. That comes out of
/// what is left of the budget, and only once the line is out: a line that was
/// never said must not quiet the one that would have been.
fn say_if_unread(
    remote: &Remote,
    channel: &str,
    caller: Caller,
    look: impl FnOnce(&Remote) -> Option<Participant> + Send + 'static,
) {
    let started = Instant::now();
    let (remote, asked) = (remote.clone(), channel.to_string());
    let found = within(UNREAD_BUDGET, move || {
        let me = look(&remote)?;
        let page = remote
            .messages(&asked, me.read_cursor, DEFAULT_MESSAGE_LIMIT)
            .ok()?;
        let (line, newest) = unread_line(&asked, &caller, &me, &page)?;
        Some((line, newest, me))
    });
    let Some(Some((line, newest, me))) = found else {
        return;
    };
    let said = try_warn(&line).is_ok() && !stderr_is_discarded();
    // A backlog of `500+` names no newest message, so there is none to record
    // and the hook speaks as well. It is the better notice of the two there:
    // the server counts the whole backlog, so it has what this line lacks.
    if let (true, Some(newest)) = (said, newest) {
        let channel = channel.to_string();
        within(UNREAD_BUDGET.saturating_sub(started.elapsed()), move || {
            hook::told_by_a_verb(&channel, &me, newest);
        });
    }
}

/// What `work` answers, or nothing when it takes longer than `limit`, in which
/// case it is left to end with the process.
fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tell.send(work());
        })
        .ok()?;
    told.recv_timeout(limit).ok()
}

/// The caller's own row among the participants, or nothing when it is not in
/// the channel or [`acting_as`] would refuse to say who it is.
fn own_row(channel: &str, caller: &Caller, participants: &[Participant]) -> Option<Participant> {
    let identity = acting_as(channel, caller, participants).ok()?;
    participants
        .iter()
        .find(|participant| participant.identity == identity)
        .cloned()
}

/// The one line about what `me` has not read, or nothing when that is nothing
/// anybody else wrote. Joins, leaves and closes are unread like any message,
/// but nobody is waiting on an answer to one, so they are not counted.
///
/// `page` is the first page after the read cursor. A full one does not say
/// what is after it, so neither the count nor the latest message is known, and
/// the line says `500+` and names no latest. It says so whoever wrote that
/// page, because what is past it may be from somebody else.
///
/// The command it ends in is one that reads as `me`: it carries `--as` unless
/// a bare `saneha read` would find this participant by itself (ADR-0010).
///
/// With it comes the id of the latest, where there is one to name.
fn unread_line(
    channel: &str,
    caller: &Caller,
    me: &Participant,
    page: &[Message],
) -> Option<(String, Option<i64>)> {
    let (unread, latest) = if page.len() >= DEFAULT_MESSAGE_LIMIT {
        (format!("{DEFAULT_MESSAGE_LIMIT}+"), None)
    } else {
        let unread: Vec<&Message> = page
            .iter()
            .filter(|message| {
                message.kind == MessageKind::Message && !message.written_by(&me.identity)
            })
            .collect();
        let latest = unread.last()?;
        let latest = (latest.id, latest.from.as_deref());
        (unread.len().to_string(), Some(latest))
    };
    let found_bare =
        !caller.name_given && (looks_itself_up(caller) || caller.identity() == me.identity);
    let named = (!found_bare).then_some(me.name.as_str());
    let line = hook::pointer(channel, &unread, latest, named);
    Some((line, latest.map(|(id, _)| id)))
}

/// The `list` output: aligned columns, purpose last so it can run long.
/// The `saneha list` table. `unread` adds a column of what the identity that
/// was asked about has not read — the newest message id less its read cursor,
/// and `-` where it has not joined that channel at all.
/// The channels, open ones first and closed ones after them.
///
/// Sorted by creation with no grouping, this was a list where the eight
/// finished conversations and the five live ones cost the same attention —
/// named as a consequence in [ADR-0005], which made a channel per handoff and
/// so made them accumulate faster. Closing already says a conversation is
/// over; all this does is let the listing use what the close said.
///
/// Closed channels are counted rather than printed unless `all`, because the
/// count is the useful part of eight finished conversations and the names are
/// not. `--json` is never filtered: that is the machine's view, and one that
/// quietly left channels out would be worse than a long one.
///
/// [ADR-0005]: ../docs/adr/0005-a-handoff-is-a-message-and-a-leave.md
fn channel_table(channels: &[Channel], unread: bool, all: bool) -> String {
    if channels.is_empty() {
        return "No channels yet. Create one with: saneha new\n".to_string();
    }

    let (open, closed): (Vec<&Channel>, Vec<&Channel>) = channels
        .iter()
        .partition(|channel| channel.state == ChannelState::Open);

    // Newest closed first: the one worth finding again is the one just
    // finished, and `closed_at` is on the wire already for the viewer's sake.
    //
    // It is a second, so two channels closed in the same one tie — which
    // happens: four of them were closed inside ninety seconds on the day this
    // was written. The name breaks the tie, because an order that is arbitrary
    // is still worth being the same arbitrary order every time.
    let mut closed = closed;
    closed.sort_by(|a, b| b.closed_at.cmp(&a.closed_at).then(a.name.cmp(&b.name)));

    let shown: Vec<&Channel> = if all {
        open.iter().chain(closed.iter()).copied().collect()
    } else {
        open.clone()
    };

    // Widths are measured over what is printed, so hiding the closed ones
    // does not leave the table padded for names that are not there.
    let unread_of = |channel: &Channel| match channel.read_cursor {
        Some(cursor) => (channel.newest_id - cursor).max(0).to_string(),
        None => "-".to_string(),
    };
    let width = |header: &str, cell: &dyn Fn(&Channel) -> String| {
        shown
            .iter()
            .map(|c| cell(c).chars().count())
            .chain(std::iter::once(header.chars().count()))
            .max()
            .unwrap_or(header.len())
    };
    let name_width = width("NAME", &|c: &Channel| c.name.clone());
    let state_width = width("STATE", &|c: &Channel| c.state.as_str().to_string());
    let newest_width = width("NEWEST", &|c: &Channel| c.newest_id.to_string());
    let unread_width = width("UNREAD", &unread_of);

    let mut out = String::new();
    let mut row = |name: &str, state: &str, newest: &str, unread_cell: &str, purpose: &str| {
        out.push_str(&format!(
            "{name:name_width$}  {state:state_width$}  {newest:newest_width$}  "
        ));
        if unread {
            out.push_str(&format!("{unread_cell:unread_width$}  "));
        }
        out.push_str(purpose);
        out.push('\n');
    };

    row("NAME", "STATE", "NEWEST", "UNREAD", "PURPOSE");
    for channel in &shown {
        row(
            &channel.name,
            channel.state.as_str(),
            &channel.newest_id.to_string(),
            &unread_of(channel),
            channel.purpose.as_deref().unwrap_or("-"),
        );
    }

    // Said even when there are no open channels, so a listing that looks empty
    // explains itself rather than reading as a server with nothing on it.
    if !all && !closed.is_empty() {
        if open.is_empty() {
            out.push_str("No open channels.");
        }
        out.push_str(&format!(
            "{}{} closed — saneha list --all\n",
            if open.is_empty() { " " } else { "" },
            closed.len()
        ));
    }
    out
}

/// The `participants` output: identity first, because that is what a message
/// is addressed to, then where and what it is running in.
fn participant_table(channel: &str, participants: &[Participant]) -> String {
    if participants.is_empty() {
        return format!("Nobody has joined {channel} yet. Join it with: saneha join {channel}\n");
    }

    let width = |header: &str, of: fn(&Participant) -> &str| {
        participants
            .iter()
            .map(|p| of(p).chars().count())
            .chain(std::iter::once(header.chars().count()))
            .max()
            .unwrap_or_else(|| header.chars().count())
    };
    let identity_width = width("IDENTITY", |p| &p.identity);
    let harness_width = width("HARNESS", |p| &p.harness);
    let host_width = width("HOST", |p| &p.host);
    let away = |p: &Participant| if p.away { "away" } else { "here" };
    // The read cursor is a message id, so it is as wide as the widest id.
    let read_width = participants
        .iter()
        .map(|p| p.read_cursor.to_string().len())
        .chain(std::iter::once("READ".len()))
        .max()
        .unwrap_or(4);

    let mut out = format!(
        "{:identity_width$}  {:harness_width$}  {:host_width$}  {:4}  {:read_width$}  {}\n",
        "IDENTITY", "HARNESS", "HOST", "AWAY", "READ", "JOINED"
    );
    for participant in participants {
        out.push_str(&format!(
            "{:identity_width$}  {:harness_width$}  {:host_width$}  {:4}  {:read_width$}  {}\n",
            participant.identity,
            participant.harness,
            participant.host,
            away(participant),
            participant.read_cursor.to_string(),
            participant.joined_at,
        ));
    }
    out
}

/// What goes under the `participants` table when somebody has not read what
/// they were sent: a line each, and nothing at all when nobody has anything
/// overdue. Whoever sent it, since the table is about the channel.
fn overdue_lines(overdue: &[Overdue]) -> String {
    let mut out = String::new();
    for one in overdue {
        let what = if one.more {
            // The first was not looked for, so it is the last that has an age.
            format!(
                "{} or more messages sent to them, the last #{}",
                one.count, one.newest
            )
        } else if one.count == 1 {
            format!("#{}, sent to them", one.newest)
        } else {
            format!(
                "{} messages sent to them, #{} to #{}, the first",
                one.count, one.oldest, one.newest
            )
        };
        let who = if one.away {
            format!("{} is away and has", one.recipient)
        } else {
            format!("{} has", one.recipient)
        };
        out.push_str(&format!(
            "{}{who} not read {what} {} ago\n",
            if out.is_empty() { "\n" } else { "" },
            crate::api::how_long(if one.more {
                one.newest_age
            } else {
                one.oldest_age
            }),
        ));
    }
    out
}

/// How far a message body is set in under its header.
const INDENT: &str = "    ";

/// The `read` output: a header line naming the message, then its body indented
/// under it, with a blank line between messages. A system message is one line,
/// because the server writes it and it is one sentence.
///
/// Recipients are shown by name alone when only one participant in the channel
/// answers to that name, which is the same rule a mention is resolved by, so
/// what is printed is what can be typed back. A broadcast is `everyone`, which
/// nothing can be confused with: `→ all` would read as the `@all` mention,
/// which is a list of names and not the same message at all.
/// It prints one message at a time, through `print`, and answers with the id
/// of the last message that reached the reader, or `None` if none did.
///
/// One write per message rather than one for the whole lot, so that when a
/// reader walks away part-way through, what it did take can be marked as read
/// and what it did not is still waiting. Nothing that was not delivered is
/// ever counted, which is what makes `saneha read brisk-otter | head` safe.
fn transcript(
    messages: &[Message],
    participants: &[Participant],
    mut print: impl FnMut(&str) -> Result<Printed>,
) -> Result<Option<i64>> {
    let mut delivered = None;
    for (index, message) in messages.iter().enumerate() {
        // Every message but the first has a blank line before it, and it
        // belongs to the message it precedes: a message that never arrives
        // must not leave a stray line behind either.
        let separator = if index > 0 { "\n" } else { "" };
        let block = format!("{separator}{}", entry(message, participants));
        if print(&block)? == Printed::ReaderGone {
            break;
        }
        delivered = Some(message.id);
    }
    Ok(delivered)
}

/// One message: its header line, and its body set in under it.
fn entry(message: &Message, participants: &[Participant]) -> String {
    if message.kind.is_system() {
        return format!(
            "#{}  {}  ·  {}\n",
            message.id, message.created_at, message.body
        );
    }

    let from = message.from.as_deref().unwrap_or("system");
    let to = if message.recipients.is_empty() {
        "everyone".to_string()
    } else {
        message
            .recipients
            .iter()
            .map(|identity| short_name(identity, participants))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = format!(
        "#{}  {}  {}  → {}\n",
        message.id, message.created_at, from, to
    );
    for line in message.body.lines() {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&format!("{INDENT}{line}\n"));
        }
    }
    // What the message carries, under what it says, with the id first because
    // the id is what `saneha fetch` is given.
    for attachment in &message.attachments {
        out.push_str(&format!(
            "{INDENT}{ATTACHMENT_MARK}  {}  {}  {}\n",
            attachment.id,
            attachment.filename,
            human_size(attachment.size)
        ));
    }
    out
}

/// What marks an attachment line, so a reader can tell one from a line of the
/// body without reading it. A word rather than a glyph: most of what reads a
/// transcript is a model, and a word is what a word means.
const ATTACHMENT_MARK: &str = "attachment";

/// A size as a person reads it. The exact number is in `--json`; this is for
/// deciding whether to fetch the thing.
fn human_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    match bytes {
        bytes if bytes >= MIB => format!("{:.1} MiB", bytes as f64 / MIB as f64),
        bytes if bytes >= KIB => format!("{:.1} KiB", bytes as f64 / KIB as f64),
        1 => "1 byte".to_string(),
        bytes => format!("{bytes} bytes"),
    }
}

/// An identity as short as it can be said without becoming ambiguous: the name
/// alone when one participant has it, the whole identity when two do.
fn short_name(identity: &str, participants: &[Participant]) -> String {
    let Some((name, _)) = identity.split_once('@') else {
        return identity.to_string();
    };
    let sharing = participants
        .iter()
        .filter(|participant| participant.name == name)
        .count();
    if sharing == 1 {
        name.to_string()
    } else {
        identity.to_string()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_newer_server_is_the_one_direction_worth_saying() {
        // The case the second laptop sits in: a release it has not installed.
        let said = older_than_server("0.2.0", Some("0.3.0")).expect("a newer server is said");
        assert!(said.contains("0.3.0") && said.contains("0.2.0"), "{said}");
        assert!(
            said.contains("releases/tag/v0.3.0"),
            "and names the release that fixes it: {said}"
        );
        assert!(
            !said.contains("cargo"),
            "which needs no toolchain since 0.4.0: {said}"
        );

        // The ordinary state between a merge and the deploy that ships it.
        // Saying it would be telling somebody to do nothing.
        assert_eq!(older_than_server("0.3.0", Some("0.2.0")), None);
        assert_eq!(older_than_server("0.3.0", Some("0.3.0")), None);

        // Every part counts, not just the minor.
        assert!(older_than_server("0.3.0", Some("0.3.1")).is_some());
        assert!(older_than_server("0.9.0", Some("1.0.0")).is_some());
        assert!(
            older_than_server("0.10.0", Some("0.9.0")).is_none(),
            "ten is after nine"
        );
    }

    #[test]
    fn a_version_that_cannot_be_read_says_nothing() {
        // A join is not the place to be pedantic about a string that was only
        // ever meant for a person to read, and a server too old to report one
        // at all is the same silence.
        assert_eq!(older_than_server("0.2.0", None), None);
        assert_eq!(older_than_server("0.2.0", Some("")), None);
        assert_eq!(older_than_server("0.2.0", Some("next")), None);
        assert_eq!(older_than_server("0.2.0", Some("0.3")), None);
        assert_eq!(older_than_server("0.2.0", Some("0.3.0.1")), None);
        assert_eq!(older_than_server("not-a-version", Some("0.3.0")), None);

        // A pre-release sorts as its release, which errs towards silence: it
        // is never reported as behind the release it is a candidate for.
        assert_eq!(numbers("0.3.0-rc1"), numbers("0.3.0"));
        assert_eq!(older_than_server("0.3.0-rc1", Some("0.3.0")), None);
    }

    /// The names in the order the table printed them.
    fn order(table: &str, names: &[&str]) -> Vec<String> {
        let mut found: Vec<(usize, String)> = names
            .iter()
            .filter_map(|name| table.find(*name).map(|at| (at, (*name).to_string())))
            .collect();
        found.sort();
        found.into_iter().map(|(_, name)| name).collect()
    }

    /// `closed_at` is a second, and two channels closed in the same one tie.
    /// The ordering needs timestamps that differ, which a test against a live
    /// server cannot arrange without sleeping through a second.
    #[test]
    fn the_closed_ones_come_last_newest_first_and_ties_go_by_name() {
        let channels = vec![
            closed_at("older", "2026-09-09T07:00:00Z"),
            channel("live", None),
            closed_at("tied-b", "2026-09-09T08:00:00Z"),
            closed_at("newer", "2026-09-09T09:00:00Z"),
            closed_at("tied-a", "2026-09-09T08:00:00Z"),
        ];
        let names = ["live", "newer", "tied-a", "tied-b", "older"];

        let table = channel_table(&channels, false, true);
        assert_eq!(
            order(&table, &names),
            vec!["live", "newer", "tied-a", "tied-b", "older"],
            "open first, then newest closed, ties by name:\n{table}"
        );

        // And without `--all` the same list is the open one and a count.
        let hidden = channel_table(&channels, false, false);
        assert_eq!(order(&hidden, &names), vec!["live"], "{hidden}");
        assert!(hidden.contains("4 closed"), "{hidden}");
    }

    /// The three answers `different_skill` gives, two of which are silence.
    ///
    /// These cannot be reached through a `TestServer`: server and client are
    /// one crate there, so the digest reported is always the digest held. The
    /// decision is a function of two strings, so it is tested as one.
    #[test]
    fn only_a_digest_that_differs_is_worth_saying_anything_about() {
        assert!(super::different_skill(Some("abc"), "abc").is_none());

        let said =
            super::different_skill(Some("def"), "abc").expect("a differing digest is worth saying");
        assert!(said.contains("one of the two is behind"), "{said}");
        // It must not tell anybody which to update. A skill change and the
        // deploy that ships it are separate pull requests, so a client ahead
        // of the server is the ordinary state in between.
        assert!(
            !said.contains("update"),
            "it cannot know which is behind: {said}"
        );

        // A server too old to report a digest is the older of the two, so the
        // skill this binary carries is the newer one and nobody is following
        // anything stale.
        assert!(super::different_skill(None, "abc").is_none());
    }

    use super::*;
    use crate::api::ChannelState;

    fn channel(name: &str, purpose: Option<&str>) -> Channel {
        Channel {
            name: name.to_string(),
            purpose: purpose.map(str::to_string),
            state: ChannelState::Open,
            created_at: "2026-09-04T09:00:00Z".to_string(),
            closed_at: None,
            newest_id: 0,
            present: 0,
            joins: 0,
            read_cursor: None,
            overdue: false,
        }
    }

    /// The same, closed at a stated moment.
    fn closed_at(name: &str, closed: &str) -> Channel {
        Channel {
            state: ChannelState::Closed,
            closed_at: Some(closed.to_string()),
            ..channel(name, None)
        }
    }

    #[test]
    fn command_line_is_well_formed() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn empty_listing_says_so() {
        assert_eq!(
            channel_table(&[], false, false),
            "No channels yet. Create one with: saneha new\n"
        );
    }

    #[test]
    fn listing_aligns_on_the_longest_name() {
        let table = channel_table(
            &[
                channel("brisk-otter", Some("the refactor")),
                channel("a-much-longer-channel", None),
            ],
            false,
            false,
        );
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("NAME "), "{:?}", lines[0]);
        assert!(lines[0].contains("STATE"));
        assert!(lines[0].ends_with("PURPOSE"));
        assert!(lines[1].starts_with("brisk-otter "), "{:?}", lines[1]);
        assert!(lines[1].ends_with("the refactor"), "{:?}", lines[1]);
        // A channel with no purpose still fills the column.
        assert!(lines[2].ends_with(" -"), "{:?}", lines[2]);

        let state_column = |line: &str| line.find("open").or_else(|| line.find("STATE"));
        assert_eq!(state_column(lines[0]), state_column(lines[1]));
        assert_eq!(state_column(lines[1]), state_column(lines[2]));
    }

    fn participant(identity: &str, session_id: Option<&str>, pid: Option<u32>) -> Participant {
        held(
            identity,
            session_id,
            pid,
            pid.and_then(identity::process_start),
        )
    }

    fn held(
        identity: &str,
        session_id: Option<&str>,
        pid: Option<u32>,
        pid_started_at: Option<String>,
    ) -> Participant {
        let (name, host) = identity.split_once('@').expect("name@host");
        Participant {
            identity: identity.to_string(),
            name: name.to_string(),
            host: host.to_string(),
            harness: "claude".to_string(),
            session_id: session_id.map(str::to_string),
            pid,
            pid_started_at,
            cwd: Some("/repos/saneha".to_string()),
            madari_pane: None,
            away: false,
            read_cursor: 0,
            joined_at: "2026-09-04T09:00:00Z".to_string(),
            left_at: None,
        }
    }

    #[test]
    fn an_empty_participant_listing_says_how_to_join() {
        assert_eq!(
            participant_table("brisk-otter", &[]),
            "Nobody has joined brisk-otter yet. Join it with: saneha join brisk-otter\n"
        );
    }

    #[test]
    fn the_participant_listing_aligns_and_names_the_away_ones() {
        let mut left = participant("saneha-claude@quadhost", None, None);
        left.away = true;
        let table = participant_table(
            "brisk-otter",
            &[
                participant("notes-method-claude@macbookpro", None, None),
                left,
            ],
        );
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("IDENTITY "), "{:?}", lines[0]);
        assert!(lines[0].ends_with("JOINED"), "{:?}", lines[0]);
        assert!(lines[1].contains("here"), "{:?}", lines[1]);
        assert!(lines[2].contains("away"), "{:?}", lines[2]);

        // The identity column is padded to the longest identity, so the
        // harness starts in the same place on every line.
        let harness_column = |line: &str| line.find("  claude").or_else(|| line.find("  HARNESS"));
        assert_eq!(harness_column(lines[0]), harness_column(lines[1]));
        assert_eq!(harness_column(lines[1]), harness_column(lines[2]));
    }

    #[test]
    fn a_live_session_is_one_that_is_someone_else_and_still_running() {
        let mine = Some("session-mine");
        let running = std::process::id();
        let live = participant("a@h", Some("session-theirs"), Some(running));
        assert!(session_is_live(&live, mine));

        // The same session coming back is a resume, however alive it is.
        let same = participant("a@h", mine, Some(running));
        assert!(!session_is_live(&same, mine));

        // A process that has finished, and a participant that recorded no
        // session at all.
        let gone = participant("a@h", Some("session-theirs"), Some(u32::MAX));
        assert!(!session_is_live(&gone, mine));
        let unrecorded = participant("a@h", None, Some(running));
        assert!(!session_is_live(&unrecorded, mine));
        let pidless = participant("a@h", Some("session-theirs"), None);
        assert!(!session_is_live(&pidless, mine));

        // The pid is alive but it is not the process that was recorded: the
        // number was handed on, and the session it belonged to is over.
        let reused = held(
            "a@h",
            Some("session-theirs"),
            Some(running),
            Some("Thu Jan  1 00:00:00 2015".to_string()),
        );
        assert!(!session_is_live(&reused, mine));
        // Nothing recorded about the process is not evidence that it is there.
        let unpinned = held("a@h", Some("session-theirs"), Some(running), None);
        assert!(!session_is_live(&unpinned, mine));
    }

    fn message(id: i64, from: Option<&str>, recipients: &[&str], body: &str) -> Message {
        use crate::api::MessageKind;

        Message {
            id,
            channel: "brisk-otter".to_string(),
            kind: if from.is_some() {
                MessageKind::Message
            } else {
                MessageKind::Join
            },
            from: from.map(str::to_string),
            about: None,
            recipients: recipients.iter().map(|to| (*to).to_string()).collect(),
            body: body.to_string(),
            attachments: Vec::new(),
            created_at: "2026-09-04T09:00:00Z".to_string(),
        }
    }

    /// One attachment, as a message carries it.
    fn attachment(id: &str, filename: &str, size: u64) -> crate::api::Attachment {
        crate::api::Attachment {
            id: id.to_string(),
            filename: filename.to_string(),
            size,
            content_type: "text/markdown".to_string(),
            created_at: "2026-09-04T09:00:00Z".to_string(),
        }
    }

    /// The three messages a rendering test needs: a system one, one addressed
    /// to somebody with a body that breaks across lines, and a broadcast.
    fn conversation() -> Vec<Message> {
        vec![
            message(1, None, &[], "alice@macbookpro joined"),
            message(
                2,
                Some("alice@macbookpro"),
                &["bob@quadhost"],
                "first\n\nthird",
            ),
            message(3, Some("bob@quadhost"), &[], "and back"),
        ]
    }

    fn roster() -> Vec<Participant> {
        vec![
            participant("alice@macbookpro", None, None),
            participant("bob@quadhost", None, None),
        ]
    }

    #[test]
    fn nothing_unread_prints_nothing_at_all() {
        let mut printed = String::new();
        let delivered = transcript(&[], &[], |block| {
            printed.push_str(block);
            Ok(Printed::Delivered)
        })
        .expect("print");

        assert_eq!(printed, "");
        // Nothing arrived because there was nothing to send, so there is
        // nothing to mark as read either.
        assert_eq!(delivered, None);
    }

    #[test]
    fn a_transcript_sets_each_body_under_its_own_header() {
        let mut printed = String::new();
        let delivered = transcript(&conversation(), &roster(), |block| {
            printed.push_str(block);
            Ok(Printed::Delivered)
        })
        .expect("print");

        assert_eq!(delivered, Some(3));
        assert_eq!(
            printed,
            "#1  2026-09-04T09:00:00Z  ·  alice@macbookpro joined\n\
             \n\
             #2  2026-09-04T09:00:00Z  alice@macbookpro  → bob\n\
             \x20   first\n\
             \n\
             \x20   third\n\
             \n\
             #3  2026-09-04T09:00:00Z  bob@quadhost  → everyone\n\
             \x20   and back\n"
        );
    }

    #[test]
    fn what_a_message_carries_is_listed_under_it() {
        let mut carrying = message(2, Some("alice@macbookpro"), &[], "the handoff");
        carrying.attachments = vec![
            attachment("0123456789abcdef0123456789abcdef", "handoff.md", 2048),
            attachment("fedcba9876543210fedcba9876543210", "notes.txt", 1),
        ];

        let printed = entry(&carrying, &roster());
        assert_eq!(
            printed,
            "#2  2026-09-04T09:00:00Z  alice@macbookpro  → everyone\n\
             \x20   the handoff\n\
             \x20   attachment  0123456789abcdef0123456789abcdef  handoff.md  2.0 KiB\n\
             \x20   attachment  fedcba9876543210fedcba9876543210  notes.txt  1 byte\n"
        );
    }

    #[test]
    fn a_size_is_written_for_someone_deciding_whether_to_fetch_it() {
        assert_eq!(human_size(0), "0 bytes");
        assert_eq!(human_size(1), "1 byte");
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(25 * 1024 * 1024), "25.0 MiB");
    }

    #[test]
    fn a_reader_that_walks_away_leaves_the_rest_unread() {
        // The reader takes the first message and goes, the way `head` does.
        let mut printed = String::new();
        let mut taken = 0;
        let delivered = transcript(&conversation(), &roster(), |block| {
            taken += 1;
            if taken > 1 {
                return Ok(Printed::ReaderGone);
            }
            printed.push_str(block);
            Ok(Printed::Delivered)
        })
        .expect("print");

        // Only what arrived counts as read; the rest is still waiting.
        assert_eq!(delivered, Some(1));
        assert_eq!(
            printed,
            "#1  2026-09-04T09:00:00Z  ·  alice@macbookpro joined\n"
        );

        // A reader that was never there marks nothing at all.
        let delivered =
            transcript(&conversation(), &roster(), |_| Ok(Printed::ReaderGone)).expect("print");
        assert_eq!(delivered, None);

        // A write that failed for a real reason is a failure, not an empty
        // read: nothing is marked and the command says so.
        let broken = transcript(&conversation(), &roster(), |_| {
            Err(anyhow!("the disk is full"))
        });
        assert!(broken.is_err());
    }

    #[test]
    fn a_recipient_is_shortened_only_while_the_name_is_its_own() {
        let alone = [participant("bob@quadhost", None, None)];
        assert_eq!(short_name("bob@quadhost", &alone), "bob");

        let shared = [
            participant("bob@quadhost", None, None),
            participant("bob@macbookpro", None, None),
        ];
        assert_eq!(short_name("bob@quadhost", &shared), "bob@quadhost");
        // Anything that is not an identity is printed as it came.
        assert_eq!(short_name("bob", &shared), "bob");
    }

    #[test]
    fn the_participant_listing_says_how_far_each_one_has_read() {
        let mut read = participant("bob@quadhost", None, None);
        read.read_cursor = 42;
        let table = participant_table("brisk-otter", &[read]);
        let lines: Vec<&str> = table.lines().collect();
        assert!(lines[0].contains("READ"), "{:?}", lines[0]);
        assert!(lines[1].contains("42"), "{:?}", lines[1]);

        let read_column = |line: &str| line.find("42").or_else(|| line.find("READ"));
        assert_eq!(read_column(lines[0]), read_column(lines[1]));
    }

    #[test]
    fn a_body_is_the_words_as_typed() {
        assert_eq!(
            message_body(&["hello".to_string(), "there".to_string()]).expect("body"),
            "hello there"
        );
        // A lone `-` means standard input, which this test does not feed.
        assert_eq!(
            message_body(&["-".to_string(), "x".to_string()]).expect("body"),
            "- x"
        );
    }

    #[test]
    fn an_argument_that_is_only_whitespace_is_not_an_argument() {
        assert_eq!(trimmed(Some("  brisk  ")).as_deref(), Some("brisk"));
        assert_eq!(trimmed(Some("   ")), None);
        assert_eq!(trimmed(None), None);
    }
}
