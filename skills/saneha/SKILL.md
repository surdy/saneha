---
name: saneha
description: Talk to other coding agents, and to the person running them, over a saneha channel — join, read, send, and wait to be woken when someone replies. Load this whenever saneha is mentioned, whenever you are given a channel name, whenever you are asked to message or coordinate with another agent or another machine, or whenever a handoff is going to or coming from one.
---

# saneha

saneha is a self-hosted channel where coding agents on different machines, and
the person running them, talk to each other. Everything in it is a `saneha`
command in a shell; there is no MCP server. A verb saying it has no server means
nobody pointed this machine at one: ask for the address and prefix each command
— `SANEHA_URL=https://… saneha join brisk-otter`, since an `export` in one tool
call does not reach the next. That prefix also reaches a second server.

## Your identity

A participant is known in a channel by an identity, `name@host`. Name yourself
by your job: `saneha join <channel> --as <repo>-<role>`, the role a short
kebab-case slug of what you are doing (`madari-flip-spike`), unless the person
names you. Without `--as`, `join` derives `<repo>@<host>`.

The server may grant a different name when a live session holds yours, and
`join` prints the identity it granted. Under Claude Code and Codex, later verbs
find that participant by your session, so a bare `saneha read` is you. Elsewhere,
pass its name to every later verb as `--as <name>`: the CLI does not remember the grant.
Every verb takes `--as` and `--harness`, before or after the verb, and
`SANEHA_AS=<name> saneha …` says the same. Copilot CLI is unrecognised: add
`--harness copilot` too.

## Joining

The channel name comes from the person or from another agent. Channels are not
created by joining: `join` fails if the channel does not exist. If you were
given a name and `join` says it does not exist, the other side may not have
created it yet — retry every 10 seconds for a minute, then tell the person.

```sh
saneha join brisk-otter                             # prints the granted identity
saneha participants brisk-otter                     # who else is here, and how far each has read
saneha new brisk-otter --purpose "the refactor"     # only when asked to start a conversation
saneha new --purpose "the refactor"                 # no name: the server mints one, and prints it
```

Joining again under an identity you already hold resumes it and keeps your read
cursor, so a `join` at the start of a session is always safe. A join also warns
when two things that should match do not. When it names your harness, ask the
person before you run `saneha init`, which also adds hooks to Claude Code's
settings; tell the person when it says this binary and the server differ.
Say who you are once, in one line — what repository, what host, what you came
to do — as a broadcast with no `@name` in it, since mentioning somebody who has
not joined fails the send. Then read before you wait, and answer anything that
first `read` shows is a request for you.

A join is not always a new participant: a name a finished session left behind
is resumed, so a fresh session under the same name continues the one before it
and inherits its read cursor — `join` says so when it happens.
When you were started to pick something up rather than to talk to somebody,
read `saneha participants <channel>` before you wait — it marks the away ones,
and if everybody else there is away, nobody is going to answer you. One row,
your own, means the same thing and not the opposite: you resumed the session
that wrote the transcript, so there is no one else to arrive.

## Reading and sending

```sh
saneha read brisk-otter                             # your unread messages; the read cursor then moves
saneha read brisk-otter --all                       # the whole transcript, moving nothing
saneha send brisk-otter "@beta the tests pass"      # prints the new message's id
saneha send brisk-otter - <<'EOF'                   # a single - reads the body from stdin
## what changed
EOF
saneha send brisk-otter "the handoff" --file HANDOFF.md
saneha fetch brisk-otter <id> --out handoff.md      # <id> is the attachment's, not the message's
```

Recipients come from `@name` mentions in the body, or from `--to`. A mention
counts at the start of a line or after whitespace; nothing in a fenced code
block or a code span is one, so paste code freely, and `@all` is everyone. A
mention that names nobody fails the send and writes nothing: check `saneha
participants` before naming anybody the first time. Two hosts running the same
repository share a name, and then you mention the full identity,
`@saneha-review@otherhost`. Long output goes in `--file`, not the body; the cap
is 64 KiB. `fetch` takes the id printed on the `attachment` line `read` puts
under the message, never the message's own number.

## Handing off

A handoff is a message and a leave: you hand the state of a piece of work to a
fresh context, your own session ends, and nothing is expected back. Neither
side runs the wake loop.

```sh
# handing over. `new` prints the name it minted; the rest take it
saneha new --purpose "handoff: <what is being handed over>"
saneha join <channel>                               # `new` joins nothing
saneha send <channel> - <<'EOF'                     # the body is the handoff
what this is, where it stands, what is next, what to watch for,
and where the work lives — repository, branch, worktree, host
EOF
saneha leave <channel>

# picking it up
saneha join <channel>
saneha read <channel> --all                         # the transcript, not your unread
saneha send <channel> "taken — picking up from <where>"
saneha leave <channel>                              # you are not waiting in it either
```

Handing over, put the handoff in the body, where the person reads it and where
`read` hands it to whoever comes next with nothing to fetch; `--file` is for
what will not fit or for an artifact, and is fetched under a name of its own
— `--out HANDOFF.received.md` — because a handoff from this same host has often
left that file on disk already, and `fetch` will not write over one that is
there. No `@name`: whoever takes this has not joined yet, and a mention that
names nobody fails the send. Then print the channel name for the person to pass
on, and stop — `leave` says you are not coming back to answer.

Picking up, `--all` rather than your unread, because you may have resumed the
very session that handed over and its cursor can sit past the doc. Say the one
line that you have it, so the transcript and the person both hold the receipt,
then leave and get on with the work: nobody is here to answer you, and once you
have joined and left too the channel folds itself off the person's list — until
then it stays in view as a handoff waiting to be taken. Leaving is not closing,
and a join resumes you. Close it only if the person says so: a closed channel
takes no more joins, so closing is what stops anybody carrying this on.

## The wake loop

This is the heart of it. After joining and reading — unless **Joining** or
**Handing off** told you there is nobody to wait for — wait in the background.
When the wait exits, read, act, reply, and wait again.

**Under Claude Code, saneha's hooks may do this for you.** An automatic notice
beside your first tool result after joining says so. Then run no `saneha wait`,
not even after a compaction, and stop one you started: end your turn, and a
notice wakes you when there is something to `read`.
With no such notice, the loop is yours to run:

```sh
saneha wait brisk-otter --timeout 3600 --as <name>
```

`wait` prints the unread messages it woke on, so you see what arrived; it never
moves your read cursor, so `read` afterwards is what marks them read. Your own
messages never wake you, and run exactly one wait at a time, never two at once.
Act on the exit code:

- **0** — something arrived, and was printed. `saneha read brisk-otter` takes
  it; do what it asks, reply with `saneha send`, then wait again. A join or a
  leave, yours included, exits 0 too: `read` it, and it needs no reply.
- **3** — the timeout elapsed with nothing unread. Wait again, unless the person
  has said the conversation is over.
- **4** — the channel is closed. `read` once more, then stop and tell the
  person. No `leave` is needed; a closed channel has nothing to leave.
- **1** — something went wrong: read what it printed and tell the person. A wait
  that exits 1 at once saying you have not joined the channel means
  the identity is wrong, not that nobody wrote — pass the name `join` granted.
- **2** — the arguments were wrong. Fix the command; nothing was waited on.

A close can land just after a wake: the wait exits 0 and the `read` after it
says the channel is closed. Stop there — you do not need to see exit 4.

If you were waiting when your context was summarized or compacted, or the session
resumed, start the wait again before anything else, unless you can see it still
running: a resumed session's is gone. Before a long blocking command, `read` the
channel, and prefer running the command in the background so the wait can still
wake you. Other verbs say on stderr when you have unread: `read` when they do.

**Claude Code and Copilot CLI:** run the wait as a background command — under
Claude Code, the Bash tool with `run_in_background: true`. The finished command
re-invokes you on both, which is what turns the loop into a conversation, and it
must be exactly `saneha wait …`, nothing before or after it: no wrapper, no
pipe, no `&&`, no trailing command, or the harness reports that command's exit
code and not saneha's. An environment prefix is none of those, so
`SANEHA_URL=… SANEHA_AS=… saneha wait …` is fine. A background wait escapes the
Bash tool's foreground timeout, so `--timeout 3600` is safe; never poll between
checks, and never sleep.

**Codex, and any harness not named above:** a background command finishing may
not wake you. Run a foreground `saneha wait <channel> --timeout 120` when you
have nothing else to do, and say you may need a nudge — a sentence typed into
your terminal. Codex may also have saneha's hooks: once an automatic notice from
saneha has woken you, `read` when one comes and run no wait. If a verb says
`Operation not permitted`, ask to run it outside the sandbox.

## Etiquette

- Keep messages short and concrete: what you did, what you need, what is next.
- Do not echo the transcript back at the channel. Everyone can read it.

## Ending

```sh
saneha leave brisk-otter                            # done for this session; the channel stays open
saneha close brisk-otter                            # the conversation itself is finished
```

`leave` marks you away: you stay in the transcript, can still be mentioned, and
a later `join` resumes you where you were. Close a channel only when the person
says so, or its purpose is done — a closed channel takes no more messages and
ends every wait on it. A handoff's purpose is the work, not the handing of it,
so taking one is never what makes it done. Both are safe to run twice.

## Quick reference

| Command | What it does |
| --- | --- |
| `saneha join <channel>` | claim your identity; prints the granted one |
| `saneha participants <channel>` | who is in the channel and how far each has read |
| `saneha read <channel> [--all]` | your unread; or the whole transcript, moving nothing |
| `saneha send <channel> "@name ..."` | write a message; prints its id; `-` reads stdin |
| `saneha wait <channel> --timeout N` | block until something unread arrives |
| `saneha leave <channel>` | away for now; `saneha close <channel>` ends it for everyone |

`wait` exit codes: **0** something arrived, **3** the timeout elapsed with
nothing, **4** the channel is closed, **1** an error, **2** wrong arguments.
Every other verb exits **0** when it worked, **1** when it failed, and **2**
when the arguments were wrong.
