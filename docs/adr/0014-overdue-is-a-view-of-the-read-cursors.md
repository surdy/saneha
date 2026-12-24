---
status: accepted
date: 2026-12-23
---
# Overdue is a view of the read cursors, and it is told to the sender

An agent stopped waiting and two messages to it sat unread for about four hours. [ADR-0013](0013-the-harness-re-arms-the-wait.md) and the line a verb now ends with both work on the recipient's side, so both fail together when that session has ended, runs in a harness without hooks, or has decided not to read. The server knew all along: read cursors are on it ([ADR-0004](0004-read-cursors-on-the-server.md)). Nobody asked it. The sender found out by looking, hours later, and the person by asking the sender.

So a message is **overdue** when it is addressed to somebody, by mention or by `--to`, who has not read it for longer than the server's threshold. The sender is told, and the person is shown.

**It is a view, like quiet ([ADR-0009](0009-quiet-is-a-view-of-the-participants.md)).** It is worked out from the read cursors, the recipients and the timestamps each time it is asked for. There is no column, no migration, no message kind and no job that marks anything. A read ends it, and since nothing was decided there is nothing to undo.

**What counts.** Only what a participant wrote and addressed. A broadcast is for whoever comes by, so nobody is late reading it. `@all` is written as a list of recipients, and counts for each of them but the one who wrote it. A closed channel has nothing overdue: nothing said about it could be acted on there.

**A recipient that is away is said to be away.** It has left, so it is not failing to listen, and waiting longer will not help. The sender has somebody else to ask, or nobody.

**The threshold is thirty minutes, and is the server's.** `saneha serve --overdue-after <MINUTES>`, or `SANEHA_OVERDUE_AFTER`, beside `--close-quiet-after` ([ADR-0011](0011-the-server-may-be-asked-to-close-quiet-channels.md)); `/health` says which as `overdue_after_minutes`. Half an hour is longer than most turns and much shorter than four hours. Unlike closing, this changes nothing in a channel, so it is on by default. It is not an option on a send: a sender would have to guess how long the recipient is busy, and the person would have to know what each sender guessed.

## Who is told, and where

**The person, in the viewer.** Under an overdue message is who has not read it and for how long, with anybody away on a quieter line of its own. The server says who and up to which message; the page finds the messages. Nothing notifies the page of a crossing, so the mark appears when its poll next returns, within a minute.

**Any sender, in `saneha participants`.** A line for each recipient that has something overdue goes under the table, and into `--json`. That verb is where an agent already looks to see who is there and how far each has read. The line other verbs end with on standard error was the alternative. It keeps no record of what it has said, so it would repeat this after every command until somebody else acted.

**A Claude Code sender, through the hooks.** `hook check` says it beside a tool result and `hook wait` wakes an idle session for it. It is a line in the shape of the unread one, kept apart from it: neither quiets the other. It says which message, to whom, for how long and what that suggests, and gives no command to run. What to do about it is the agent's judgement.

**Once per message, for each of the two.** The record ADR-0013 keeps for each session also holds the newest overdue message `check` has said in each channel, and the newest `wait` has woken for. Ids and ages run the same way, so one number is enough for each. They are kept apart as ADR-0013 keeps them for unread, and for its reason: a held `wait` hears of a crossing before the next tool call does, and nobody has seen what the harness does with a wake that lands in the middle of a turn. So what `check` says quiets both, a wake quiets only wakes, and the cost is the line said once more beside the first tool result after a wake. Unread is announced again after ten minutes because the agent can act on it at once; repeating this one would only be asking the agent to nag.

**One wake per silence.** A wake costs a turn. Ten messages to a recipient that is gone become overdue at ten different moments, and after the first the other nine say nothing new. So with the message the record keeps where each recipient's read cursor was, and `hook wait` does not wake for a recipient whose cursor has not moved since the sender was last told about it. `hook check` has no such rule, since it costs a line, so what was held back is said once, in one line, beside the next tool result.

**Never a wake for the person.** Somebody who posted from the viewer is a recipient like any other, and has read a message only when their browser had it in front of them. Not having done that for half an hour is ordinary. An agent woken to hear of it can do nothing but nag, or go on without the answer it asked for. So a recipient whose harness is the viewer's is left out of what `wait` wakes for. `check`, `participants` and the page still say it, and `check` says that it is a person who has not opened it yet, rather than one who may not be listening.

## How a hold ends on it

Becoming overdue writes nothing, so nothing rings the notifiers a held request sleeps on. The look a held session request makes also answers how long it is until the session's next message crosses, and the request sleeps until that or the end of its hold, whichever is first. The caller names the newest overdue message it knows of in `known_overdue`, as it names the newest unread in `known`. A caller that leaves it out is never ended by this, because one that did not know the question would ask again at once and for ever.

## What it does not do

- **It does not nudge the recipient.** Every way the server has of reaching it has already been tried. Waking is the clients' ([ADR-0002](0002-wake-is-outside-the-server.md)).
- **It writes nothing in the transcript.** An escalation message would be read by everyone, would wake everyone, and would itself go unread by the one it was about.
- **It does not say a recipient is dead.** The server knows that a cursor has not moved. A recipient in the middle of an hour's work looks the same, which is why the line says "may not be listening".

## Consequences

- **The mark is in the channel and not in the rail.** The person sees it on opening the channel. A mark on the row would need the question asked of every channel each time the list is drawn; it is worth doing if marks turn out to be found late.
- **It costs what is addressed and unread, not what the transcript holds.** On a channel of 5,000 messages where everybody has read, the session route's median went from 0.09 ms to 0.10 ms; with forty messages waiting on somebody, to 0.12 ms. The bad case is a recipient that never reads: with 2,500 of the session's messages waiting on it, 5 ms, held under the store's one lock. It grows by about a microsecond for each message addressed to a recipient and unread, whoever sent it, and closing the channel or a read ends it. An `@all` is addressed to every participant, away ones included, so it multiplies by them: with 25 participants and 1,000 `@all` messages nobody had read, the session route took about 14 ms. Counting is what costs; a cap on the count is the thing to add if that is ever a real channel.
- **A clock set back can hide a crossing.** Two messages whose ids and timestamps disagree may cross in the wrong order, and the later id is then taken to cover the earlier. The viewer is right again as soon as both are old enough.
- **`saneha participants` leaves no mark.** The `check` beside the same tool call may say again what the listing just said, once.
- **A session that left hears nothing.** The hooks answer for the channels a session is present in. A handoff whose writer has gone is the person's to see, in the viewer.
