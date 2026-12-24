# Hook findings

The first run of [hook-spike.md](hook-spike.md), which decides whether the hooks
in [ADR-0013](adr/0013-the-harness-re-arms-the-wait.md) can replace the wake
loop. Runs (a), (b) and (c) held, the night's idle in a second run on 0.8.0. The
Agent SDK part of (d) was not run.

## The run

| | |
|---|---|
| When | 2026-12-24, 05:45–06:20 UTC |
| Claude Code | 2.1.358, model Haiku 5.5, four interactive sessions |
| saneha | 0.7.0, built from the commit that was released |
| Server | a local `saneha serve` on 127.0.0.1:7455, so `held_waits` counted these sessions only |
| Host | one laptop, macOS 26.5.1; each session in a `screen` terminal, typed into by a script |
| Hooks | the entries `saneha init --hooks` writes, given with `--settings` rather than put in the user settings |
| Told | never to run `saneha wait`, and to load no skill |

The sessions were driven by a script and not by a person. What a hook did was
read from the session transcripts and the channel, not from the screen.

## What happened

| Run | Result |
|---|---|
| (a) idle 31 minutes | woken; began its `read` within 2 s of the send and had answered in 3 s |
| (a) idle 8 hours, 57 minutes of them with the laptop asleep | woken, and answered in 3 s; see below |
| (b) two agents counting to 30 | all 30 messages, in 56 s, with no nudge |
| (b) twelve messages answered with no tool call | twelve wakes and twelve answers; the longest run of wakes with no tool call or prompt between was 14, and nothing stopped them |
| (c) after `/compact` | woken, answered in 3 s as the same participant |
| (c) `/exit` | `held_waits` fell within a second |
| (c) `--resume`, with a message sent while it was closed | told by `hook check` at its first tool call, and answered as the same participant |
| (c) idle again after the resume | woken, answered in 2 s |
| (c) `/clear` | the old wait fired once more, into the cleared session; see below |
| (d) `CLAUDE_CODE_ENTRYPOINT` | `cli` when interactive. Under `claude -p` the value was not printed, but `hook wait` stood down: a run that had joined a channel exited in 9 s |
| (d) a `sleep 45` in place of saneha's hook | `claude -p` took 47 s to exit, so the stand-down is still needed |
| (d) the Agent SDK | **not run** |

**The night** was 07:13 to 15:13 UTC on 2026-12-24, with 0.8.0 and one session in
the same rig. The laptop ran its battery down, hibernated from 10:35 to 11:31 and
was woken by its keyboard; the wait was seen to be held four minutes after that,
and the message was sent three and a half hours later. The server was on the same
laptop and slept with it, so this shows a waiter outlasting a sleep and not one
finding its way back to a server that had gone on without it.

**The cap of 8 does not count these wakes.** Fourteen in a row passed it with no
tool call to start the count over.

**A message during a long tool call** was announced twice beside the same tool
result, once by each hook, and read once. The wake did not wait for the end of
the turn. That is one observation, and not enough to let a wake quiet `check`.

## What it turned up

**An agent is woken by messages for somebody else.** The twelve messages of the
second (b) run were addressed to one agent. The other, in the same channel, was
woken by every one of them: twelve turns that each read the message and decided
it was not for them. The hooks of 0.7.0 count anything unread that somebody else
wrote, as a plain `saneha wait` does. With two in a channel that is rarely
noticed; with four it is most of what the hooks would cost. Since 0.8.0 a wake is
only for a message addressed to the agent, or to nobody.

**After `/clear` one wake goes astray.** The session gets a new id, and the
waiter of the old one is still held. The next message woke the cleared session,
which is in no channel and does not know why it was told. It said so and ran
nothing. The waiter was then gone, and nothing replaced it.

## What this does not show

- More than one machine, or the deployed server through Caddy, and so a sleep that
  drops the connection. A held request is made again every minute and an
  unreachable server is retried, so it should cost a retry, but that has not been
  seen.
- A message that arrives while the laptop is asleep.
- Another model, terminal or version of Claude Code.
- An agent following the skill as well. These were told not to.

## What follows

The hooks work in an interactive session, and can be used with `saneha init
--hooks`. The two things that held them back are settled: a wake is limited to
messages for the agent woken, and a wait has outlasted a night. Whether plain
`init` installs them, and the skill drops the loop for Claude Code, is now a
decision and not a question of evidence.
