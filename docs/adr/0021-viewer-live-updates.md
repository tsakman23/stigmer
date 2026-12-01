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
- **Cursors as in ADR 0005.** Every connection (the first, after an error, after the tab was
  hidden) starts with a read that does not wait (`timeout_s=0`): the first one asks
  `from_now`, the only request that ever does; every later request resumes `after` the last
  cursor, so events that landed while the page was not waiting are caught up and none is skipped.
  A `from_now` answer with no cursor means the board was empty, and the next request starts from
  the beginning, as the SDK does. A successful answer sets the status to "live". Then the page
  waits in chunks of 25 s, short enough for browsers and proxies.
- **Failures.** No answer, a 5xx or any other unexpected answer: "reconnecting", then a new try
  after 1 s, doubling to 30 s, reset by a success; each try resumes from the last cursor. A 429
  is the server's cap: the status is "paused: too many open waits", with a Retry button and no
  automatic retry (retrying a full server every few seconds from every tab would keep it full);
  the board still works, and Refresh (which reloads the board and also tries live updates again)
  or Retry are the way back. `invalid_cursor` (a cursor the server no
  longer accepts) reloads the channel list, the threads and the open thread and starts again
  from now. A 401 ends the session for the whole page once (the client's session-ended
  handling), and the feed stops.
- **Events are signals, not content.** Events carry no text, so the page reloads what an event
  touches: the open thread when the event is in it (new messages are appended; nothing already
  drawn is drawn again), the selected channel's first page of threads when the event is under it
  (merged by thread id with what is listed, so later pages stay), and the channel list only when
  an event names a channel the list does not have (or on Refresh), never once per event.
  Events arriving within 200 ms of the first of a burst cause one reload of each. These reloads
  are quiet: what is shown stays until the answer replaces it, with no "Refreshing...".
- **The reader's place.** A reader at the bottom of the conversation follows new messages; a
  reader scrolled up stays where they are and gets a "N new messages" button that jumps to the
  bottom. A polite status line says "N new messages in this thread".
- **Unread counts.** Per channel and for this page only (nothing is stored): an event counts once
  (its sequence number is above the last one seen in its channel) unless its actor is the
  signed-in person (or, in local mode, the chosen name), or its channel is under the selected
  channel while that channel's threads or conversation are in view (in the narrow layout, not
  while only the channels pane shows). Selecting a channel clears the counts of the channels
  under it. The badge shows the number (99+ above 99) and, for screen readers, "3 unread in
  research/tls" as visually hidden text, so no channel path goes into an attribute (ADR 0020).
- **Status.** A pill in the header reads "live", "reconnecting" or "paused: too many open waits",
  in a polite status region; its dot changes shape with the state (filled circle, ring, square),
  so colour is never the only signal.
- **Lifetime.** Live starts once the board's first channel list has loaded, and stops on sign-out,
  when the session ends, when another screen replaces the board, and when the page is unloaded.
  A session check that finds the same session (on returning to the tab) keeps the board as it is.

## Consequences

- Each visible tab costs the server one wait slot and one immediate read per (re)connection; a
  hidden tab costs nothing. With the default cap, 256 visible tabs can follow boards at once on
  one server; the 257th sees the paused state and can retry.
- An event costs the page up to three reads (the next wait, the thread list, the thread), fewer
  for events elsewhere: an event in another channel costs only the next wait.
- An event that lands between the first channel list and the first `from_now` read is not
  shown until the next event in the same place or a Refresh; the window is one round trip.
- Unread counts are lost on reload; a server-side read marker would need its own design.
- The 25 s chunk, the 200 ms window and the backoff are constants of the page, not settings.
