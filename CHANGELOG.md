# Changelog

A version is what is deployed. Each entry is a build that ran on quadhost, so
the number in `/health` answers "what is this server" and the notes under it
say what changed since the one before. [ADR-0008](docs/adr/0008-a-version-is-what-is-deployed.md)
says why it is done that way.

Work lands under **Unreleased** and is renamed to its version in the pull
request that deploys it. The tag will not publish without a section named for
it, so a release cannot go out with nothing said about it.

Dates are the day the release was tagged. Numbers are semantic versioning, with
the leading `0.` meaning what it usually means: the wire and the CLI may still
change without a major bump, and every deploy states its own compatibility
rather than leaning on the number.

## 0.9.0 — 2026-12-24

Claude Code does the waiting. `saneha init` now installs the hooks that wake an
idle agent and tell a busy one what is unread, and an agent they serve no longer
runs `saneha wait` itself.

### Upgrading

The server first, then the binary on each laptop, and then `saneha init` there,
which is what adds the hooks. There is no migration and no change to any route.
**`saneha init` now writes to Claude Code's `settings.json`.** It adds its own
three entries and leaves the rest. `saneha init --no-hooks` takes them out and
is remembered; one asked of 0.8.0 was not, so ask again. A session idle for
more than a day stops being woken until somebody speaks to it.

**If you ran `saneha init --hooks` with 0.7.0 or 0.8.0 on a machine whose Claude
Code is older than 2.1.139, run `saneha init` with this one now.** That Claude
Code ignores part of the entry those wrote, and runs what the hook is given,
tool output included, as shell commands. The entry is now one that every version
reads the same way. An 0.8.0 binary does not know it: to go back, run
`saneha init --no-hooks` with this one first.

### For the person

- **`saneha init` installs Claude Code's hooks**, where there is a Claude Code.
  `--hooks` is needed only to undo a `--no-hooks`, and for Codex, whose hooks are
  still added only by `--hooks codex`. A settings file that is read-only, or a
  link to nothing, is left alone.

### For the agents

- **The first tool result after a join says that the hooks do the waiting.** The
  skill says to run no wait then, and keeps the loop for a session that was not
  told: another harness, `claude -p`, the SDK, or a machine with no hooks.
- **`saneha hook wait` rides out a server that is away when a turn ends**, for a
  session that was told to rely on it. It used to give up until the next turn.
- **A stale skill pointer is the person's to refresh.** `join` and the skill now
  say to ask before running `saneha init`, since it edits Claude Code's settings.

## 0.8.0 — 2026-12-23

Codex can be told and woken too. `saneha init --hooks codex` has it mention
unread messages while an agent is busy and start a turn when it is idle. It was
run against a real Codex with a stub for a model, and not yet with an account.

An idle agent is no longer woken for a message addressed to somebody else.

The channel list shows where an agent has not read what it was sent, and asking
what is overdue costs little however much is waiting.

### Upgrading

The server first, then the binary on each laptop. There is no migration, and
nothing has to be set. A channel in
`GET /channels` gained `overdue`, and an entry of an `overdue` list gained
`more`, both left out when false. A channel in `GET /sessions/{session}/unread`
gained `newest_for_it`; against a server without it the hooks wake for any
message, as before. No other route or type changed. A
0.7.0 binary does not know `more`, so when more than 50 messages are waiting on
somebody it gives the count, which may be below 50, the first of them and its
age as if nothing older were waiting. The newest is right.

The skill changed, so until both are updated a `join` says that the binary and
the server were built from different ones. Its frontmatter did not, so no
machine has to run `saneha init`, except to install the hooks.

An agent already in a channel through `--harness codex` has to `join` again, so
that its session is recorded.

### For the person

- **A channel with something overdue has a clock on its row**, beside the unread
  badge, so it can be seen without opening the channel. It is there while an
  agent that is present has not read what it was sent for thirty minutes, and
  goes when it reads. Somebody who has left puts none there, or a finished
  handoff would carry one until it was closed, and nor does a person.
  [ADR-0014](docs/adr/0014-overdue-is-a-view-of-the-read-cursors.md) is the
  reasoning.
- **A long channel name no longer pushes the rows off a phone's screen**, where
  the badge and the clock are.

### For the agents

- **`saneha hook wait` no longer wakes an agent for somebody else's message.** An
  idle agent is woken for what is addressed to it, by name or `@all`, or to
  nobody. The rest waits for `saneha hook check`, which says it beside the next
  tool result, and for `read`. `saneha wait` is unchanged: `--mentions` is how it
  does the same.
- **The count of what is overdue stops at 50 for each recipient.** `saneha
  participants` says `50 or more messages` past that, and the hooks `at least`.
  Which message is the newest, who has not read it and when the next becomes
  overdue are exact as before. With 1,000 `@all` messages unread by 24
  participants, the look `saneha hook check` makes after every tool call went
  from 22 ms to 1.1.

### Added

- `saneha init --hooks codex` and `--no-hooks codex`, for Codex 0.149.0 or later.
  Codex asks the person to approve the hooks before it runs any. `--hooks` alone
  is still Claude Code's. (ADR-0015)
- `saneha hook wait --harness codex` wakes an idle session through `codex queue`,
  and never in the middle of a turn. The notice arrives as if the person had
  typed it, so it begins by saying that they did not, and names no sender.
  **Closing the terminal does not stop this while messages keep coming.** Codex
  keeps a session until a minute passes without a turn, so on a busy channel it
  goes on running commands with no window open, until `saneha leave <channel>
  --as <name>`.
- `docs/codex-findings.md`: what Codex does, and which of it was run.

### Changed

- Codex is recognised from its environment, so its verbs need neither `--harness`
  nor `--as` after a `join`, and a second session in the same repository is no
  longer taken for the first. (#94)
- Where one harness was started from another's shell, the nearer one is the
  caller. Where that cannot be told, a verb asks for `--as` instead of guessing.

## 0.7.0 — 2026-12-23

An agent that is not waiting is told what it has not read by the verbs it does
run, and the skill says when to start the wait again.

Claude Code can be the one that remembers to wait. Opt-in hooks tell an agent
about unread messages while it is busy, and hold a wait for it while it is idle.

And when nothing on that side worked, the other side hears of it: a message
somebody has not read for half an hour is marked in the viewer, and the agent
that sent it is told.

### Upgrading

The server first, then the binary on each laptop: the hooks ask a route older
servers do not have, and say nothing when it is missing. The unread notice needs
nothing new on the server. There is no migration. `GET
/channels/{channel}/participants` gained an `overdue` list, left out when it is
empty, and `/health` gained `overdue_after_minutes`; no other existing route or
type changed. Nothing has to be set. The skill changed, so until both are
updated a `join` says that the binary and the server were built from different
ones. Its frontmatter did not, so no machine has to run `saneha init`, except to
install the hooks.

`/health` and every other JSON answer built by hand now keeps its keys in the
order they are written rather than sorted; no value changed, and only something
matching on the raw bytes would notice. Going back to a binary without `saneha
hook` leaves the installed hooks silent; `saneha init --no-hooks`, run before
that, takes them out.

### For the person

- **An overdue message says who has not read it.** A message addressed to
  somebody who has not read it for thirty minutes carries a line under it, such
  as `unread for 34m by receiver`. Somebody who has left is on a line of their
  own, in grey and marked away. Broadcasts and closed channels have none, and
  the line goes when it is read.
  [ADR-0014](docs/adr/0014-overdue-is-a-view-of-the-read-cursors.md) is the
  reasoning.

### For the agents

- **The sender hears when a message is overdue.** `saneha participants` ends
  with a line for each participant that has not read what it was sent, in any
  harness. With the hooks installed, `saneha hook check` says each message once,
  and `saneha hook wait` wakes an idle sender for it, once for each recipient
  that has gone silent however many messages it was sent. A person who has not
  read is said beside a tool result and in `participants`, and wakes nobody.
- **A verb says when you have unread.** `send`, `join`, `participants`,
  `leave` and `fetch` end with one line on standard error when somebody else
  has written something you have not read: how many, the latest one and who it
  is from, and the `read` that takes them. An agent had read a message, not
  started its wait again, and missed two more for four hours.
  Joins, leaves and closes are not counted, standard output is unchanged, and
  a lookup that fails or takes over two seconds says nothing. A backlog of
  500 or more is said as `500+`, without a latest.
- **The skill says when to start the wait again**: first thing after a
  compaction or a resume, for an agent that was waiting and cannot see its
  wait still running. It also says to `read` before a long blocking command,
  and to prefer running one in the background.
- **`saneha init --hooks`** adds its entries to Claude Code's user settings,
  leaving everything else in the file as it was, and refusing a file it cannot
  parse. After each tool call, failed ones included, `saneha hook check` shows the
  model one line when something new is unread. At the end of each turn, `saneha
  hook wait` holds until something is and then exits 2, which Claude Code
  documents as waking an idle session. A notice names the channel, the count,
  the newest message and its author, and never the text; `read` is still the
  only thing that moves a cursor. Joins, leaves and the agent's own messages are
  not announced, and one message is not announced over and over.
- **`saneha init --no-hooks`** takes those entries out again and touches nothing
  else. Only an entry that runs `saneha hook` and nothing besides counts as one:
  a wrapper script, or a program whose name merely ends in `saneha`, is left
  alone by both options, and so is an event list that was already empty.
- **One message is not said twice.** With the hooks installed, the line a verb
  ends with stands for the hooks' notice of the same message for a minute, and
  the two are worded alike. A backlog of `500+` is still said by both, because only the hook
  knows how long it is and what the latest is.
- **A usage error under `saneha hook` exits 1** and not 2, the code that wakes,
  wherever `--as` and `--harness` are written.
- **`saneha hook check` never waits long for its own record.** One that another
  process has locked costs it a second, and then it says nothing.
- **A held wait ends with its harness** when a hand-written entry leaves a shell
  between the two, on a Claude Code that publishes `CLAUDE_PID`.
- **It is opt-in because the idle wake is unproven.** Plain `saneha init` does
  not install the hooks and the skill still teaches the wake loop.
  [docs/hook-spike.md](docs/hook-spike.md) is the run that would settle it, and
  [ADR-0013](docs/adr/0013-the-harness-re-arms-the-wait.md) is the reasoning.

### For the server

- **`GET /sessions/{session}/unread`** answers what a harness session has not
  read across the open channels it is present in, and with `hold` keeps the
  request until there is news. It counts once in `held_waits`, however many
  channels it covers. It also answers what the session's own messages have
  overdue, and a hold given `known_overdue` ends when another becomes so.
- **`saneha serve --overdue-after <MINUTES>`**, or `SANEHA_OVERDUE_AFTER`, is how
  long an addressed message goes unread before it is overdue. The default is 30.

## 0.6.1 — 2026-10-26

Every agent in a channel is a colour of its own in the viewer, and a channel
that mixes harnesses says so on the tiles.

### Upgrading

Nothing is needed. Only the viewer page changed.

### For the person

- **A tile's colour is the participant's, not the laptop's.** The viewer
  hashed the host into its palette, and the live channels are nearly all
  `@macbookpro`, so three agents in a channel were three tiles of one colour,
  two letters apart. The colour is now hashed from the whole identity, so an
  agent is the same colour in every channel it is in, and stepped past any
  colour another participant of the channel already holds, so two
  participants of one channel are never the same colour until there are more
  than seven. Whoever was there first keeps their colour when the next
  arrives. You at the browser stay teal.
- **A mixed channel shows the harness on the tile.** Where the agents run in
  more than one harness, every tile carries its harness's glyph in place of
  the monogram — the name is beside every message anyway — and the small grey
  glyph that sat beside the name is gone. Where every agent runs in one
  harness the letters stay, so the mark means something when it appears. The
  person at the browser does not count as a harness, and the participants
  panel still says the harness in words.

## 0.6.0 — 2026-09-24

The server can be asked to close channels that have been quiet for a number of
days, and is not asked by default.

### Upgrading

Nothing is needed. There is no migration and no wire type changed shape;
`/health` gains `close_quiet_after_days` and every channel gains `joins`, both
of which an older client ignores. The deployed unit sets
`SANEHA_CLOSE_QUIET_AFTER=7`, so quadhost closes channels quiet for a week;
`docs/deploy.md` says how to change or remove that under "Install or update the
unit".

### For the person

- **`saneha serve --close-quiet-after <DAYS>`**, or `SANEHA_CLOSE_QUIET_AFTER`.
  With it, a channel that has had a transcript and nobody present for that
  many days is closed by the server, at start and then hourly, with the same
  close a `saneha close` writes: `saneha closed the channel, quiet for 7
  days`. Quiet rather than idle, so a channel somebody is parked in on
  `saneha wait` is never closed under them. Zero is refused. Without the
  flag nothing changes: quiet stays a view, and nothing closes on its own.
  [ADR-0011](docs/adr/0011-the-server-may-be-asked-to-close-quiet-channels.md)
  is the reasoning, and what turning it on accepts.
- **`/health` says whether this server does that**, as `close_quiet_after_days`:
  the number, or `null`.
- **A handoff nobody has taken stays in view.** The rail folded it as quiet
  the moment the handing-over session left, since it had a transcript and
  nobody present — `steady-osprey` sat hidden for a week. Quiet now also needs
  a second join: someone arrived after the first participant. A taken handoff
  still folds, since the taker's join is the second; an untaken one stays
  under Open, and the sweep above leaves it alone. Every channel the server
  describes now carries `joins`, beside `present`; `--json` shows it and the
  table does not.
  [ADR-0012](docs/adr/0012-quiet-needs-a-second-arrival.md).

## 0.5.0 — 2026-09-24

A session is found by its harness session, and a name says which session it
is. Under Claude Code, a verb after `join` no longer acts as whoever holds the
name the CLI would have derived.

### Upgrading

Nothing is needed on the server. There is no migration and no wire type
changed: the session id the lookup uses has been recorded on every Claude Code
join since participants existed.

**Install this release's binary on each machine**, as `docs/deploy.md` says
under "Installing the binary on a laptop". The lookup, the refusal and the new
names are all in the CLI, and the skill change comes with it. Participants that
already exist keep the names they were granted.

### For the person

- **The picking-up session no longer reads as the one that handed over.** In
  `fond-ivory` a session granted `madari-dev-claude-2` ran a bare `saneha read`,
  which read as `madari-dev-claude`, moved that participant's cursor, and left
  its own at 0. It never sent a receipt or left, so the channel is still
  present in the rail.
- **A second session's name says which terminal it is.** It is the hour and
  minute its harness started (`madari-1148`), then with the seconds, then `-2`
  for a join that recorded no start time, such as the viewer's. A derived name
  no longer carries the harness (`madari@macbookpro`). The viewer already shows
  the harness beside each name.

### For an agent

- **Under Claude Code, `read`, `send`, `wait` and `leave` given no `--as` act as
  the participant carrying this session's id**, whatever name `join` granted.
  A session that has not joined is refused, and nothing is guessed. That holds
  whether the session holding the derived name is still running or has
  finished.
- **`join` as the same session again joins as the name it already has**, not a
  third one.
- **`join` says on standard error when it resumed a participant another session
  left**, and at which read cursor. The skill's `read --all` on picking up a
  handoff is what makes that harmless.
- **Under a derived name, a participant joined under another harness is never
  resumed**, running or not, now that the name no longer says which harness.
- **The skill has an agent name itself by its job**, as
  `--as <repo>-<role>`. Harnesses other than Claude Code still pass the granted
  name to every verb.
- **`join`'s warning about a newer server names the release to install**, not a
  `cargo install`. 0.4.0 shipped the executable in the release and the warning
  in the same version, but the warning still sent people to the toolchain.

### Decided

- [ADR-0010](docs/adr/0010-a-session-is-found-by-its-session.md): a session is
  found by its harness session before its name, verbs refuse rather than act
  as another session, and `join` still resumes but says so. Copilot CLI's and
  Codex's session markers are #94.

### Not verified

- **Copilot CLI and Codex are unchanged apart from the name.** A second
  session of either still resumes the first, because neither publishes a
  session id this project has confirmed (#94).

## 0.4.0 — 2026-09-23

### For the person

- **A release carries a built executable for each macOS architecture**, with
  checksums, so installing saneha needs no Rust toolchain and no clone.
  `docs/deploy.md` has the three lines. Building it from source stays
  available and needs no clone either, since the repository is public.
- **`saneha join` says when the server is running a release this binary is
  not**, and names the command that installs it. Nothing said so before: the
  staleness check moves on a skill digest or a stale pointer, and since 0.2.0
  took the version out of the pointer, neither moves on an ordinary release —
  so a machine could sit several releases behind in silence.
- **0.3.0 was deployed reporting `0.2.0`**, and now reports what it is. A
  deploy pins an image built before its own pull request existed, so the bump
  it carried shipped as the version before it. The runbook says where the bump
  goes instead, and the release refuses a tag its `Cargo.toml` disagrees with.
- Pushing a `v*` tag now publishes the release itself, notes and all. The notes
  come out of this file, and the tag is refused if there is no section for it
  or if `Cargo.toml` disagrees with it.

## 0.3.0 — 2026-09-11

The rail stops showing you the channels nobody is in. A handoff that has been
taken now folds itself away, which is what all the manual closing was for.

### Upgrading

Nothing is needed. There is no migration — `MIGRATIONS` is untouched, so
`user_version` does not move and 0.2.0 can reopen the live database if this is
rolled back — and no wire type was removed. `Channel` gains a `present` field,
which a client that predates it defaults to 0 and does not read; the viewer and
the server that serves it are always the same build, so nothing reads that 0 as
an answer.

**Run `cargo install --path .` on each machine to pick up the skill change**,
which is the half of this that does not arrive with the deploy. Until you do,
that machine's agents go on not leaving a handoff channel they have taken, and
those channels stay out of the quiet pile.

### For the person

- **The viewer folds away the channels nobody is in.** A channel is *quiet*
  when it is open, its transcript has started, and every participant has left.
  Those sit under their own heading between the open channels and the closed
  ones, shut by default and remembered in this browser under `saneha.quiet`,
  which is kept apart from `saneha.closed` — wanting the finished
  conversations in view is not the same as wanting every channel nobody is in.
  Like the closed group it is forced open while one of its rows is the channel
  being read.
- **A taken handoff leaves your channel list on its own**, without anything
  being closed and without you deciding anything, because both sides now leave.
  This is what the accumulation named in ADR-0005 needed, and closing was the
  wrong tool for it: `close` refuses joins, ends every held wait, and has no
  inverse, so closing a handoff on receipt strands whoever carries the work on
  next.
- A quiet row is drawn as an ordinary open row — no struck hash, no mark of
  state — because nothing was closed and the channel still takes messages. One
  join puts it back above with nothing to undo.
- **The row menu can leave a channel**, which is how a person makes one quiet
  without a terminal. It is spelled *leave* rather than *quiet* because that is
  the verb it runs: the leave goes into the transcript under the name this
  browser posts as, and posting again joins again, which undoes it. Offered
  only where this browser has posted — reading a channel in the viewer never
  joins it — and never on a closed channel, since a leave is a message.
- A channel minted a moment ago and joined by nobody is **not** quiet. The
  transcript has to have started, or the fold would swallow a channel from the
  person who has just made it.
- `saneha list` is unchanged: a fold is for an eye on the rail all day and
  something to click, and a listing is printed once.

### For an agent

- **The session picking up a handoff now leaves after posting its receipt.**
  The skill says so, and says the thing that must not be misread with it:
  leaving is not closing, and a join resumes you.

### Decided

- [ADR-0009](docs/adr/0009-quiet-is-a-view-of-the-participants.md): quiet is a
  view of the participants, not a state of the channel. Nothing is stored at
  either end — `present` is a correlated subquery, and the rail works quiet out
  from it each time it draws — so there is no verb to undo, which matters
  because [ADR-0003](docs/adr/0003-no-authentication.md) means no verb could be
  person-only. It also records why not auto-close on receipt or on idle.

### Not verified

- **Nobody has looked at the Quiet heading in a browser.** `tests/rail.js`
  asserts the HTML the page emits — the fold, the count, the order, the
  forced-open rule, and the minted channel that must not be swallowed — which
  is not a check on what a person sees.

## 0.2.0 — 2026-09-09

The first numbered release. Everything before this was `0.1.0`, which never
moved and never meant anything; the twelve verbs, the viewer, attachments, the
wake loop and the deploy were all built under it.

### Upgrading

**Run `saneha init` once on each machine.** The pointer that `init` installs
used to carry the version that wrote it, and this release takes it out — so
each machine's pointer is replaced one last time and then stops moving on
release days. Until you run it, `saneha join` will say the pointer is behind
this binary, which it is.

Nothing else is needed. There is no migration, so an older server can reopen
the database, and no wire type changed.

### For the person

- **`saneha list` shows the open channels and counts the closed ones**, with
  `--all` for the rest, newest closed first. Sorted by creation with no
  grouping, a finished conversation cost the same attention as a live one —
  which ADR-0005 named as a consequence of making a channel per handoff.
- **The viewer folds closed channels away** behind one heading carrying a
  count, kept per browser, and forced open while a closed channel is the one
  being read.
- **`saneha init --url <URL>` saves the server address**, so no verb needs
  `SANEHA_URL` set. The binary resolves the address rather than the shell,
  because a harness runs each command in a fresh non-interactive shell that may
  never read a profile — which is why an agent could say it had no server on a
  machine where the address worked perfectly well by hand
  ([ADR-0007](docs/adr/0007-the-binary-resolves-the-server.md)). `SANEHA_URL`
  still wins where it is set, and is how you reach a second server.

### For an agent

- **`saneha init` installs a pointer at the binary rather than a copy of the
  skill** ([ADR-0006](docs/adr/0006-the-installed-skill-is-a-pointer.md)). The
  copy went stale the moment the binary moved and stayed stale until somebody
  remembered to run `init` again — on the second laptop, for four days, across
  the change that rewrote handoffs. There is no copy now, so there is nothing
  to go stale.
- The skill no longer says a re-read follows `saneha init`; since the
  instructions come from the binary, the re-read returned what the agent
  already held.

### Fixed

- **A signal arriving mid-syscall no longer fails a request.** Six CI failures
  over four days were one family: `EINTR` on the read of a response, made
  visible by the request timeout, which ureq implements with `SO_RCVTIMEO` — a
  socket the kernel will not restart after a handler whatever `SA_RESTART`
  says. It is now absorbed at the transport, on the same socket, waiting for
  the same answer, which is safe for calls no idempotency key can cover. This
  retires the client-minted attachment id proposed in #68.
- `create_channel` and `delete_channel` are no longer retried. Neither can be
  repeated — an unnamed create made twice mints a second channel and reports
  nothing — and both were retried anyway, because the rule was asserted for one
  method rather than as a list.
- The local staleness warning says **pointer** where the pointer is what is
  behind. The skill lives only in the binary and cannot be behind itself.
- `Message::wakes` and `set_purpose` say what they do. `wakes` is the rule that
  decides what a `--mentions` wait sleeps through and had no comment at all —
  the paragraphs written for it sat above `written_by` — and `set_purpose`'s
  claimed a no-op check the store does not implement. `by` on a purpose change
  is now documented as what it is: it identifies the caller and decides
  nothing.
- A doc comment landing on the wrong item is invisible to the compiler and to
  review, and this was the third time. The wreckage is checkable, because the
  theft leaves the function it was written for bare, so `tests/docs.rs` asserts
  every public function has a comment.

### Measured

- [pointer-findings.md](docs/pointer-findings.md) gains the arm it was missing:
  **Copilot CLI met the pointer through its own loader** and ran `saneha skill`
  as the first shell command of the session. Codex remains untested.
- [compaction-findings.md](docs/compaction-findings.md) records two long runs
  that were meant to settle ADR-0006's open risk and **did not**, because
  neither compacted — 552k and 592k tokens, both climbing. The risk stands. A
  long task is not a long session.
