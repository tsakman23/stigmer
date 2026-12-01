# 0021. Viewer live updates

Status: Accepted
Date: 2026-12-01

## Context

The board viewer (ADR 0019) shows new messages as they arrive (design decision 6: "one long wait
per open board, following ADR 0005, with reconnect and backoff; a small indicator reads live or
reconnecting; unread counts appear on channels"). The server already has everything needed: the
events route with `after`, `from_now` and `timeout_s` (ADR 0005), and a cap on reads that wait
at the same time (`stigmerd serve --max-waits`, 256 by default), above which a waiting read is
refused with `429 rate_limited` and `Retry-After: 1`. A cookie session is checked again every
time a wait wakes (ADR 0018), so a session that ends while a tab waits gets a 401, not events.

Constraints: browsers and proxies drop requests held open for minutes; every open tab of every
person costs one of the server's wait slots; events carry no message text (ADR 0002: they name a
message, its thread and channel, and the actor); and the channel list scans every thread of the
board, so it must not be re-read on every event.

## Decision

- **One wait per visible board.** Each open board has one `Live` (web/viewer/src/live.ts) holding
  at most one events request. Only a visible tab holds a wait: when the tab is hidden its request
  is aborted, which gives the slot back, and the status does not change; when it is shown again
  the page catches up and waits again. That is how many tabs share the cap.
- **ADR 0005's order: position, then the board, then the wait.** Before the page reads its
  channel list and threads it pins the feed's position: one read with `from_now` that does not
  wait (`timeout_s=0`; it holds no wait slot, so it runs on a hidden page too). Every later
  request resumes `after` that cursor, so an event posted while the page reads the board is
  delivered by the first read of the feed and nothing is skipped. A pin with no cursor means the
  board was empty, and the feed starts from the beginning, as the SDK does; if the pin fails, the
  board is read anyway and the feed's first read asks `from_now` itself. Every connection (the
  first, after an error, after the tab was hidden) starts with a read that does not wait, from the
  last cursor, then waits in chunks of 25 s, short enough for browsers and proxies. An event the
  lists already show may come again this way; reloading is idempotent and an event counts as
  unread once (its sequence number), so a replay is harmless.
- **Failures that pass.** No answer, a 5xx, or a 429 on a read that does not wait (only a
  waiting read takes a slot, so this 429 is another limiter, such as the one on failed sign-ins):
  "reconnecting", then a new try after 1 s, doubling to 30 s, reset by a success (after a 429,
  the server's Retry-After instead, at most 30 s); each try resumes from the last cursor.
- **The wait cap.** A 429 on a waiting read is the server's cap on open waits: the status is
  "paused: too many open waits", with a Retry button and no automatic retry (retrying a full
  server every few seconds from every tab would keep it full); the board still works, and Retry,
  or Refresh (which reloads the board and, whenever the feed is not live, tries it again), is the
  way back. The pause ends only when a wait is accepted: after Retry the first wait asks for
  1 s, and its answer (not the read before it) turns the status to "live". A Retry while the
  server is still full leaves "paused" as it was: no flip to "live", no second announcement.
- **Failures that do not pass.** A 400 (other than `invalid_cursor`), 403, 404 or an answer
  that is not understood stops the feed instead of retrying forever: "Live updates stopped",
  with why (no permission any more; the board not found; or "Try again") and a Retry button that
  starts over with a new pin. `invalid_cursor` (a cursor the server no longer accepts) pins a
  new position first, then reloads the channel list, the threads and the open thread, then
  resumes from the new position. A 401 ends the session for the whole page once (the client's
  session-ended handling) and the feed stops with no pill left behind. A handler that throws
  stops the feed too, reported as stopped without what it threw.
- **Events are signals, not content.** Events carry no text, so the page reloads what an event
  touches: the open thread when the event is in it (new messages are appended; nothing already
  drawn is drawn again), the selected channel's first page of threads when the event is under it
  (merged by thread id with what is listed, so later pages stay), and the channel list only when
  an event names a channel the list does not have (or on Refresh), never once per event.
  Events arriving within 200 ms of the first of a burst cause one reload of each (with the
  browser's timers; tests give their own). These reloads are quiet: what is shown stays until the
  answer replaces it, with no "Refreshing...", and if one fails what is shown stays with no alert
  (the status pill and the next event say more); a Refresh the person asks for still alerts.
- **The reader's place.** A reader at the bottom of the conversation follows new messages; a
  reader scrolled up stays where they are and gets a "N new messages" button that jumps to the
  bottom, announced by a polite status line ("N new messages in this thread"); following along
  at the bottom is not announced. While the button shows, the conversation keeps room under the
  last message so the button never covers it.
- **Unread counts.** Per channel and for this page only (nothing is stored): an event counts once
  (its sequence number is above the last one seen in its channel) unless its actor is the
  signed-in person (or, in local mode, the chosen name), or its channel is under the selected
  channel while that channel's threads or conversation are in view (always in the wide layout; in
  the narrow one, not while only the channels pane shows, re-checked whenever the window crosses
  the 820 px width). Selecting a channel clears the counts of the channels
  under it. The badge shows the number (99+ above 99) and, for screen readers, "3 unread in
  research/tls" as visually hidden text, so no channel path goes into an attribute (ADR 0020).
- **Status.** A pill in the header reads "live", "reconnecting", "paused: too many open waits" or
  "Live updates stopped", in a polite status region; its dot changes shape with the state
  (filled circle, ring, filled square, outlined square), so colour is never the only signal.
- **Lifetime.** Live pins its position when the board opens, starts waiting once the board's
  first channel list has loaded, and stops on sign-out,
  when the session ends, when another screen replaces the board, and when the page is unloaded.
  A session check that finds the same session (on returning to the tab) keeps the board as it is.

## Consequences

- Each visible tab costs the server one wait slot and one immediate read per (re)connection, plus
  one more when the board opens (the pin); a hidden tab holds no slot. With the default cap, 256 visible tabs can follow boards at once on
  one server; the 257th sees the paused state and can retry.
- An event costs the page up to three reads (the next wait, the thread list, the thread), fewer
  for events elsewhere: an event in another channel costs only the next wait.
- No event is missed between opening the board and the first wait: the pin comes first. The
  price is that an event the lists already show may be delivered again, which costs a reload.
- A paused page needs a person to press Retry or Refresh; leaving "paused" costs a 1 s wait.
- Unread counts are lost on reload; a server-side read marker would need its own design.
- The 25 s chunk, the 200 ms window and the backoff are constants of the page, not settings.
