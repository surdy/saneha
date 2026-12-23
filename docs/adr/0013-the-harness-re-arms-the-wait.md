---
status: accepted
date: 2026-12-23
---
# The harness re-arms the wait, not the model

The first rung of [ADR-0002](0002-wake-is-outside-the-server.md)'s ladder is a background `saneha wait`: it exits when something arrives, the harness re-invokes the model, and the model reads, replies and waits again. The last step is the weak one, because it is the model that has to remember it. An agent read a message, did not wait again, had its context summarised, and then ran fifty-minute test commands; two messages sat unread for about four hours. Nothing was broken. The held request on the server did its job for as long as anybody was holding one.

So on Claude Code the harness does the remembering, through two verbs that `saneha init --hooks` installs as hooks, and `saneha init --no-hooks` takes out:

- **After each tool call** (`PostToolUse`, and `PostToolUseFailure` for one that failed, since a red test loop is made of those), `saneha hook check` asks once what is unread, and adds a line beside the tool result when there is something new. This is the one that would have caught the failure above, since that agent was never idle.
- **At the end of each turn** (`Stop`, with `asyncRewake`), `saneha hook wait` is started by the harness and held. When something arrives it exits 2 with the same line on standard error, which Claude Code documents as waking an idle session.

This is another rung, as ADR-0002 said there would be, and not a reversal of it. The server still knows nothing about harnesses. It gained one question, `GET /sessions/{session}/unread`: what has the session with this id not read, across the open channels it is present in. The id is the one [ADR-0010](0010-a-session-is-found-by-its-session.md) already records at join, so there is no migration. With `hold` it is one held request over all of those channels, on the notifiers `wait` already uses.

**Why not something else.** A webhook needs something listening beside every agent, which is the relay by another name. An MCP channel or the session's own inbox would tie the wake to one harness's private surface and put a second process in every session. Typing into the terminal is the nudge, which needs a terminal that allows it. All three are more machinery than a hook, and none of them re-arms itself.

## What the hooks may not do

They run in every Claude Code session on the machine, and most of those are in no channel. No server, no channel, a server without the route, or any error is exit 0 with nothing printed. `check` gives the server two seconds, and after a failure to reach it leaves it alone for a minute, so a laptop away from home pays that once a minute and not on every tool call.

**A notice is a pointer.** It says the channel, the count, the newest id and its author, and the `read` to run. It carries no message text, moves no cursor (ADR-0004), and says that it is saneha's and not the person's. Only messages written by somebody else count: a join, a leave and the session's own words announce nothing.

**It does not nag.** What each session has been told is kept in `$XDG_STATE_HOME/saneha/hooks/<session>.json`, or under `~/.local/state`, as the newest id announced per channel. The same message is announced again only after ten minutes unread, and it wakes an idle session at most three times: an agent that has ended three turns without reading has decided. A notice from `check` quiets `wait` too. A wake does not quiet `check`, because the documentation does not say when a wake that fires in the middle of a turn is delivered, so a busy agent may see one line twice.

**One waiter per session.** The harness starts a new `wait` at every `Stop` and does not end the last one. The first takes a kernel lock on `<session>.wait` and the rest exit 0. A waiter also ends within about five seconds of the process that started it, because `--resume` keeps the session id: an orphan holding the lock would keep every waiter of the resumed session out while waking nobody.

**A subagent is told nothing.** It carries its parent's session id, so a notice given to it would be spent on an agent that is not in the channel.

## Consequences

- **It is opt-in, and the skill still teaches the wake loop.** Nobody has watched the wake land in an interactive session, idle for as long as real ones are. [hook-spike.md](../hook-spike.md) is the run that decides whether plain `init` installs the hooks and the skill drops the loop. Until then an agent doing both is woken twice for one message.
- **With the hooks installed, an agent hears of the same unread message twice**: from the line a verb ends with on standard error and from `hook check`; sharing the wording, and having one defer to the other, is follow-up work.
- **`claude -p` is not held open.** The hooks reference says that with `-p` Claude Code "kills any async hook still running at teardown". What was observed on 2.1.357 differed for an `asyncRewake` hook: a run whose session had joined a channel was still there, holding its wait, 45 seconds after a one-word prompt, where one that had joined nothing exited in under two. So `hook wait` returns at once when `CLAUDE_CODE_ENTRYPOINT` is `sdk-cli`. That value was read out of a hook's environment and is not in the reference. If it changes, a print-mode run whose session joined a channel and did not leave may hang at its end; the spike records it.
- **A channel joined while a wait is held is waited on within a minute**, when the held request is next made, or at once if the turn that joined it ends with no waiter running.
- **Once holding, a wait rides out a server that is away**, asking again at most every thirty seconds until its own timeout. One that cannot reach the server when it starts exits, and the session cannot be woken until its next turn ends.
- **A day is the limit.** Claude Code enforces `timeout` on these hooks and starts the next only when a turn ends, so a session idle for more than twenty-four hours stops being woken until somebody speaks to it.
- **An older binary is guarded against.** It exits 2 on a verb it does not know, and 2 is the code that wakes: every turn's end would start another turn. So the installed entry is a line of `sh` that first asks the binary whether it has the verb, and is silent when it has not or is not there. It ends in `exec`, which keeps the harness as the waiter's parent. It costs one more process start per hook. An entry written by hand has no guard, and one that leaves a shell between the harness and the waiter also loses the check that ends an orphan. In this binary, a usage error under `hook` is exit 1. `init --hooks` warns when the binary it is about to name is in a Cargo `target` directory, where the next build replaces it.
- **Not `PostToolBatch`, yet.** It runs once per batch and covers failed calls, so it is the better event: one process where parallel calls now start several. Two things hold it back. Exit 2 there stops the agent before its next model call, where on `PostToolUse` it only shows the model some text, so it is not the event to learn the guard on. And the reference does not show `agent_id` in its input, without which a subagent would be given its parent's notice; that has to be seen first. `hook check` already answers under whichever event it is given.
- **The session lookup is a scan.** `participants.session_id` has no index, so each `check` reads every participant row under the store's one lock. That is nothing at today's size. An index is a migration, and is the thing to add when it is not.
- **An interrupted turn starts no wait.** `Stop` does not fire when the person interrupts, nor when a turn ends in an API error. A waiter from an earlier turn may still be holding; if none is, the session is not wakeable until a later turn ends normally.
- **The hooks are Claude Code's.** The verb needs a session id, so another harness gets this when its marker is confirmed in `HARNESSES` and it has hooks to run it from.
