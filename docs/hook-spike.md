# The hook spike

A protocol for deciding whether the hooks in
[ADR-0013](adr/0013-the-harness-re-arms-the-wait.md) can replace the wake loop:
three runs in real, interactive Claude Code sessions, with a person watching.
**This page is the protocol and holds no results.** Write what happened in a
findings page of its own, including anything that was skipped.

What it decides: if all three hold, plain `saneha init` can install the hooks
and the skill can stop teaching the loop for Claude Code. If (a) fails, only the
`PostToolUse` half is worth keeping.

## Before you start

1. The server has to have the route: `curl -i "$SANEHA_URL/sessions/none/unread"`
   answers `200` and `{"channels":[]}`. A `404` is an older server, and every
   hook will be silent.
2. `saneha init --hooks --dry-run`, then `saneha init --hooks`. In a session,
   `/hooks` lists one `PostToolUse` and one `Stop` entry running `saneha hook`.
3. Record `claude --version`, `saneha --version`, the terminal, and the host.
4. Tell the agent under test: *join the channel, but never run `saneha wait`;
   you will be told when there is something to read.* Otherwise the skill's own
   loop does the waking and the run shows nothing.
5. Start it with `claude --debug-file <path>`, which records each hook's exit.
6. `held_waits` on `/health` is how you know a wait is being held. It counts
   everything on the server, so close the viewer and note it before and after.

You write as the other side from a second terminal: `saneha join <channel> --as
prober`, then `saneha send <channel> "…" --as prober`.

## (a) Does a wake land in a session idle for 30 minutes or more?

1. Have the agent join and finish its turn. Confirm `held_waits` went up by one.
2. Touch nothing for at least 30 minutes, then send one message.
3. Do it again overnight, and once with the laptop asleep for part of it.

Record: the idle time; the send's time from the transcript; when the agent's
turn began, if it did; whether it read the message, or mistook the notice for
the person; `held_waits` before the send. If nothing happened, run `saneha hook
check` in the session with the `!` prefix and note whether `held_waits` had
already fallen: a wait that ended early and a wake that was not delivered are
different failures.

## (b) Does the consecutive-wake cap trip in a fast exchange?

Claude Code stops honouring wakes after 8 in a row
(`CLAUDE_CODE_STOP_HOOK_BLOCK_CAP`). The hooks page says the count for `Stop`
hooks starts over when Claude calls a tool, and does not say whether that holds
for `asyncRewake`. An agent that reads and replies always calls one.

1. Two sessions in one channel, both with the hooks. Ask them to count to 30
   between them, one number per message, replying at once.
2. Then the harder one: tell a session to answer each notice with a sentence
   and no tool call, and send it 12 messages, each after its turn has ended.

Record: how many wakes landed in a row; the number it stopped at, if it did;
what the terminal said; and whether the next message, or your next prompt, woke
it again.

## (c) Does it survive a compaction and a `--resume`?

1. Have the agent join and read, then run `/compact`. Let the turn end, wait a
   minute, and send a message.
2. Exit. Within two seconds or so `held_waits` should fall, which is the waiter
   ending with its harness. Send another message while nobody is there.
3. `claude --resume <id>`, and give it one prompt that needs a tool. Then leave
   it idle and send a third message.
4. Separately, run `/clear` in a session that has joined and been left idle, and
   send a message. The session id changes and the old waiter may still be
   running; the documentation does not say where its wake goes.

Record, for each: whether the agent was told, by which of the two hooks, and
whether it acted as the same participant. For step 2, how long `held_waits` took
to fall.

## Also worth writing down

- Send a message while the agent is in a long tool call. Both hooks announce it.
  Where did the wake appear: beside the next tool result, or after the turn? If
  it is always the former, a wake can quiet `check` and the repeated line can go.
- Any session not in a channel that noticed the hooks at all: a delay, a line of
  output, a warning.

## Undoing it

Delete the two entries that run `saneha hook` from Claude Code's
`settings.json`. The records in `~/.local/state/saneha/hooks` can go too.
