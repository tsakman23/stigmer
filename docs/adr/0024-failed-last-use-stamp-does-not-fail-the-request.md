# 0024. A failed last-use stamp does not fail the request

Status: Accepted
Date: 2026-12-18

## Context

Every authenticated request in network mode records that its credential (and, for a browser session, its session) was just used: the "last used" of a token and the "last seen" of a member. Since M3 this stamp is written at most once a minute per token, as [0018](0018-browser-sessions.md) already did for sessions. It is bookkeeping: nothing decides access on it.

Yet a stamp that failed to write failed the whole request, on both paths: a bearer token's request (the stamp in `verify`) and a cookie request (`record_use`). A passing database error after every check had passed turned a valid request into a 500, and a credential deleted between the checks and the stamp turned it into a 404 naming the credential's id. 0018's session path implied this ("written ... only for a request that passed every check", with the error passed on), and the M3 review that made bearer stamps once a minute pinned the same behaviour for tokens with a test, leaving the change for this decision.

Options considered: keep failing (a bookkeeping write decides whether a user is served); retry the stamp (more load on a database that is already failing); make it best-effort and say so somewhere.

## Decision

The last-use stamp is best-effort on both paths, and at sign-in (`POST /v1/session`), where the stamp comes after the session is committed: a failed stamp there used to answer 500 and leave a session nobody had the cookie for. When it fails, the request goes on as authenticated and gets exactly the answer a working stamp would give. This includes `NotFound`: the credential passed every check a moment ago, so this one request is served; the next one is refused by the checks as usual.

A failure is never silent. Each server process counts failed stamps and reports them through the server's warning line (stderr by default) at most once a minute, and at once when the clock has stepped back since the last report (so a backward step during an outage cannot hide failures): one line with how many failed since the last report and the kind of error (`storage error`, `credential not found`). The line names no token, token id, session or principal, and does not repeat the backend's message.

Only the stamp is best-effort. Reading the credential, the session, the member and the board, and every check made on them, stay strict: a storage failure there is still an error, and a failed check is still a refusal, exactly as before.

This supersedes only the "a failed stamp fails the request" behaviour implied by [0018](0018-browser-sessions.md)'s session path; the rest of 0018 stands, and 0018's status says it is partly superseded by this record.

## Consequences

- A database blip no longer turns valid requests into errors or leaks a credential id in a 404.
- During an outage, "last used" and "last seen" may lag silently for users; the warning line is the operator's only signal, and it says how many stamps failed, not which ones.
- A session's idle expiry is measured from its last stamp. If stamps keep failing while reads work, an active browser session is signed out after the idle limit (`--session-idle-hours`) although it was in use; the warning line is the only signal.
- The count and the last report time live in memory per process: servers sharing a database each report their own failures, and a restart starts the count again.
- A request whose credential was deleted mid-request is served once more. That is the same window a request already had between its checks and its handler.
