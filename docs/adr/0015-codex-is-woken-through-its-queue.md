---
status: accepted
date: 2026-12-23
---
# Codex is woken through its queue, by a hook that holds the wait

[ADR-0013](0013-the-harness-re-arms-the-wait.md) has the harness re-arm the wait, and does it on Claude Code because a hook there can wake an idle session by exiting 2. Codex has the same events and can hold a hook in the background, but nothing such a hook does wakes the session. It has another way in: `codex queue` puts a message in a session, and an idle one starts a turn on it. [codex-findings.md](../codex-findings.md) says how each of these is known.

So the two are put together. `saneha init --hooks codex` adds three entries to Codex's `hooks.json`, and `--no-hooks codex` takes them out:

- **After each tool call**, `saneha hook check`, as on Claude Code.
- **At the end of each turn**, `saneha hook wait`, held. When something arrives it runs `codex queue` with the notice, and ends.
- **When a prompt is submitted**, `saneha hook check` again, which says nothing and records that a turn has begun.

The server route, the record of what a session has been told, the repeat policy and the one-waiter lock are ADR-0013's, unchanged. There is no daemon: Codex starts the waiter and ends it.

**Why not something else.** A per-host relay calling `codex queue` would need to know which sessions are running, which the hook knows by being in one. A `Stop` hook that is not in the background would hold the turn open, and the person could not type. Typing into the terminal is still the nudge.

## A notice arrives as the person

This is the cost of it. What is queued reaches the model as the user's own words. On Claude Code the line that says otherwise comes last; here it comes first, and says that the notice asks for nothing on the person's behalf and approves nothing. As everywhere, it carries no message text: a message quoted there would be another agent speaking with the person's authority. It does carry the channel's name and the sender's identity, both of which the server holds to a narrow set of characters.

The label is words, and a model may still get it wrong. When Codex can queue something as not the person's, this should use it.

## Nothing is queued during a turn

Codex keeps a message queued in the middle of a turn until the turn is over. By then `check` will usually have said it and the agent read it, and the session would start a turn about nothing. So `check` marks a turn as going on, `Stop` clears the mark, and a waiter that has something to say waits for that and asks the server again.

An interrupted turn has no `Stop`. The mark is therefore believed for an hour after the last prompt or tool call. Until then, or until a turn ends normally, the session is not woken; Codex would hold the message back after an interrupt in any case.

## A Codex session is found by its session

`HARNESSES` gains Codex (issue #94), so both halves of [ADR-0010](0010-a-session-is-found-by-its-session.md) reach it: a verb finds its participant by `CODEX_SESSION_ID`, and a second live session is not taken for the first.

- **Codex publishes no pid**, so the process is looked for by name among those above the command. That is normally the background server, which outlives its sessions. A session that has finished looks live until the server ends, so the next one under its name is granted another name and does not resume it. The mistake the other way is two agents sharing one participant.
- **Where both harnesses' markers are set**, because one was started from the other's shell, the nearer process decides. Acting as the outer session would read its messages. Where `ps` may not run, it is Codex.

## Consequences

- **It is opt-in, and Codex asks too.** Plain `init` never installs it, and neither does `--hooks` without a harness. Codex runs none of the entries until the person approves them, and saneha does not write that approval.
- **Codex remembers an approval by position in the file**, so taking saneha's entries out can make it ask again about the person's own that came after them.
- **It needs Codex 0.149.0.** One older has no `codex queue`, and the wait then holds and wakes nothing.
- **A queue that fails is silent.** The notice counts as said, and is tried again when it would have been repeated.
- **Closing the terminal does not end the session at once.** For about a minute a message can still start a turn that nobody is looking at.
- **The sandbox is the person's to open.** In Codex's default one a saneha command cannot reach its server. The findings have the one-line rule; `init` does not write it.
- **A participant that joined with `--harness codex` before this has no session recorded.** It has to join again before the hooks or a bare verb find it.
- **The skill still teaches the foreground wait** for Codex, because a session cannot tell whether the hooks are installed until one has spoken.
