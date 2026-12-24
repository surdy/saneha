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

**The person, in the channel list.** A channel where an agent that is present has something overdue carries the same clock on its row, beside the unread badge if there is one, and says so in the row's own text. It is a shape and not only a colour; unread stays weight and a number. Without it the person sees an overdue message only in a channel they had already opened. `GET /channels` says which channels as `overdue`, and the mark goes the next time the page fetches the list, which is at once for the channel on screen and within half a minute for the others.

- **Somebody away puts no mark there.** It has left and will not read, so a finished handoff whose last word was addressed to somebody gone would be marked until it was closed. A mark that is always on is one nobody looks at. Inside the channel the grey line still says it. A session that ended without a `leave` is still present, so it does keep the clock on, until it leaves or the channel is closed. That is the case this whole decision is about, and the message really has not been read.
- **Nor does a person.** What is addressed to the person looking is their own unread badge, and half an hour away from a browser is ordinary, which is why it wakes nobody either.
- **A quiet or a closed channel has none**, since nobody is present in the first and nothing is overdue in the second. So a folded heading hides no mark.
- **It is one look at the oldest message waiting on each participant**, since messages become overdue in the order of their ids. With 200 open channels of five participants, all marked, the listing's median went up by about 0.6 ms on 4.5. The exception is a participant that sends many `@all`s and never reads: its own are stepped over one by one, and 200 channels each with 200 of them took it from about 5 ms to 20.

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

- **It costs what is waiting on each recipient, up to a bound.** On a channel of 5,000 messages where everybody has read, the session route's median is 0.13 ms, as it was before there was a bound. The count is what cost: an `@all` is addressed to every participant, away ones included, so with 25 participants and 1,000 `@all` messages nobody had read, that route took 22 ms and with 5,000 it took 114, under the store's one lock. It now looks at no more than the newest 50 messages waiting on each recipient, and takes 1.1 ms and 1.4. Limiting how far back in the ids it looks would not have done it, because the bound would still be multiplied by the participants. Where little is waiting it costs what it did: a session in thirty channels, with three messages waiting on each of five recipients in every one, takes about a millisecond either way.
- **The count and the oldest are "or more"; nothing else is.** When more than 50 are waiting on a recipient the answer carries `more`, and every surface that gives the count says "or more" or "at least" and leaves out the age of the first, which was not looked for. Who, whether it is away, the newest and the time of the next crossing stay exact. When none of the 50 is the session's own, its messages are looked for behind them, in one pass over the transcript for all the recipients. So a message does not stop being overdue by being buried. That matters to the hooks: their record is kept by the newest one and dropped when a channel has nothing overdue, so a message that fell out of the answer would never be said if it had not been yet. A message past the bound only stops being counted.
- **Looking behind the bound is not bounded itself.** It costs up to one seek for each of the session's own messages, for each recipient, when those messages are not to the recipients that are behind and alternate with somebody else's that are. A session that broadcasts while a peer sends `@all` to two dozen participants that never read is one: at 5,000 messages it takes 32 ms, against 29 before there was a bound. Stopping it early would mean saying that nothing is overdue without knowing. Closing the channel ends it, as does a read.
- **A clock set back can hide a crossing.** Two messages whose ids and timestamps disagree may cross in the wrong order, and the later id is then taken to cover the earlier. The viewer is right again as soon as both are old enough. The next crossing is likewise the next id's, so a held request may hear of such a message only when it next looks, and the channel list looks only at the oldest one waiting, so its mark and the line in the channel may disagree for a while.
- **`saneha participants` leaves no mark.** The `check` beside the same tool call may say again what the listing just said, once.
- **A session that left hears nothing.** The hooks answer for the channels a session is present in. A handoff whose writer has gone is the person's to see, in the viewer.
