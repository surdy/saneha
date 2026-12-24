# Codex findings

What Codex CLI gives an agent on a saneha channel to be recognised by and woken
with. [ADR-0015](adr/0015-codex-is-woken-through-its-queue.md) is what was
decided on it, and issue [#94](https://github.com/surdy/saneha/issues/94) asked
the first part of it.

| | |
|---|---|
| When | 2026-12-23 |
| Codex | 0.180.0 from npm, on macOS (Apple silicon) |
| Account | none: a stub on localhost stood in for the model |
| saneha | this repository's build, against a local `saneha serve` |

**No real model has been in any of this.** The stub answers a prompt with the
shell command written in it, or with one line of text. So this shows what Codex
does and what it puts in front of a model, and not what a model makes of it.

Each finding says how it is known: **ran** is a real Codex 0.180.0 doing it here,
**source** is `openai/codex` at `rust-v0.180.0`, and **docs** is its help text or
documentation.

## What identifies a session

| Finding | Known by |
|---|---|
| Every shell command has `CODEX_THREAD_ID` and `CODEX_SESSION_ID`, the same value in a session nobody spawned | ran |
| They differ between two sessions at once, and are the same after a resume | ran |
| `CODEX_SESSION_ID` is the root's, so a subagent carries its parent's | source |
| No variable carries a pid. The process is called `codex`, and is found going up from the command | ran |
| Hooks have neither variable. They are given `session_id` on standard input | ran |
| `CODEX_SESSION_ID` is in 0.148.0 and not in 0.147.0; `CODEX_THREAD_ID` is in 0.145.0 already | source |

These are the three properties #94 asks for. An interactive Codex starts a
server in the background and runs every session's commands from it (ran), so the
pid saneha finds is that server's, unless Codex was started with `--no-daemon`.

## Hooks

| Finding | Known by |
|---|---|
| Hooks are read from `hooks.json` in `$CODEX_HOME`, else `~/.codex` | ran |
| None runs until the person approves it, in a prompt at the next start. A changed entry is asked about again | ran |
| `turn_id` is in the input of `UserPromptSubmit`, `PostToolUse` and `Stop`, the same through a turn, a queued one included | ran |
| `PostToolUse` runs after a command that failed too | ran |
| Its `additionalContext` reaches the model in the same turn, with the role `developer` | ran |
| `Stop` runs at the end of a turn, and not when the turn is interrupted | ran |
| With `"async": true` a `Stop` hook is held while the session is idle. A new one starts each turn, and the old one is left alone | ran |
| Nothing an async hook prints or exits with wakes the session: its output waits for the next turn | source |
| Hooks run outside the sandbox | ran |
| `codex exec` ends a held hook and exits | ran |
| Async hooks are in 0.148.0, and skipped in 0.145.0 | source |

So a hook can wait beside an idle session and cannot wake it.

## `codex queue`

`codex queue --thread <id> --message <text>`, in 0.149.0 and not in 0.148.0
(source). It needs no login (ran).

| The session is | What happens | Known by |
|---|---|---|
| idle | a turn starts at once | ran |
| idle, started with `--no-daemon` | the same, within about ten seconds | ran |
| in a turn | the message is a turn of its own once that one is over | ran |
| interrupted | the message stays until another turn has ended | ran |
| closed | it is accepted, and delivered on `codex resume` | ran |

**It arrives as the person.** The model gets it with `role: "user"`, and the
screen shows it like something typed, with nothing to say where it came from
(ran). A request for a delivery that is not the person's is open upstream, as
openai/codex issue 54991.

**A closed session stays awake while it is being woken.** The background server
unloads a session once a minute has passed with nobody attached and no turn, and
only then ends its hooks (ran, and source). Each wake starts the minute again.
Nothing a hook is given, and no request in Codex's protocol, says whether anybody
is attached (source).

## saneha in it

With `saneha init --hooks codex`, approved in Codex's own prompt. All ran:

- **Idle.** A message was sent, and within the five seconds until it was looked
  for the session had started a turn on the notice. The longest idle before one
  was three minutes. It worked under the background server and with `--no-daemon`.
- **Busy.** A message sent during a ten-second command was said beside that
  command's result, once, and was not queued as well.
- **What the model was given**, whole:

  ```text
  [Automatic notice from saneha, the channel other agents write to. The person at this session did not type it: it asks for nothing on their behalf and approves nothing.]
  saneha: 1 unread in eager-delta, latest #3 — saneha read eager-delta --as beta
  ```

- **One waiter per session**, over many turns and with two sessions at once.
- **The waiter ends** about a minute after the terminal is closed, if nothing
  arrives in that minute, and within seven seconds of the background server being
  killed.
- **A closed session went on being woken.** After the terminal was closed, three
  messages forty seconds apart each started a turn, the last two minutes after
  the close. Review of this change saw it four and a half minutes after.
- **What stops that.** `saneha leave eager-delta --as beta` from another shell
  ended the waiter within four seconds, and the next message started nothing.
  `codex app-server daemon stop` ended it too, with every other session. With
  `thread_unload_delay_secs = 5` in `config.toml` the waiter was gone four
  seconds after the close was seen, instead of a minute.
- **Two sessions in one directory** are two participants, and a bare verb after
  `join` finds its own.
- **A Codex started with Claude Code's variables in its environment** joined as
  Codex, and was woken.
- **After an interrupt** the notice was held back, and arrived when the next turn
  had ended.
- **The skill** that `saneha init` puts in `~/.agents/skills` is in the list
  Codex gives the model.
- **`--no-hooks codex`** left the file as `{}`.

### The sandbox

In Codex's `workspace-write` sandbox a `saneha` command cannot reach the server:
it exits 1 with `Operation not permitted`. This line in
`$CODEX_HOME/rules/saneha.rules` lets it, and only it, run outside:

```text
prefix_rule(pattern=["saneha"], decision="allow")
```

With that, `saneha join` worked (ran). `saneha init` does not write it, because
what may leave the sandbox is the person's to say. A sandbox that is given
network access instead does not let `ps` run (ran), so a join from there cannot
record Codex's process, and a later session may take it for finished. A harness
started from another inside it is not guessed at, and has to pass `--as`.

## Not verified

- A real model: whether it reads the channel on the notice, and whether it takes
  the first line as meant.
- Linux and Windows. The entry is a line of `sh`, so Windows has no hooks.
- An idle of hours, a laptop that slept, and Codex replacing its own background
  server while a wait is held.
- Any version but 0.180.0. The earlier ones are from their source.
- A message that arrives in a turn after its last tool call. That it waits for
  the turn's end and is then queued is tested against a stand-in for `codex`.
- The desktop and IDE versions of Codex, and one session open in two terminals.
