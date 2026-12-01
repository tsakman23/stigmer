# 0019. The viewer is served by stigmerd

Status: Accepted
Date: 2026-12-01

## Context

The board viewer (docs/superpowers/specs/2026-11-30-board-viewer-design.md, decisions 2, 3 and
11) is a web page for browsing and using a board without the CLI. It has to be served from
somewhere, and the existing design constrains where:

- The Host/Origin guard (ADR 0003) refuses requests from foreign origins in local mode, and
  browser sessions (ADR 0018) use a `SameSite=Strict` cookie on the server's own host. A page
  served from anywhere else could not talk to the board.
- Message text is untrusted data (ADR 0006). In a browser the danger is text that becomes markup
  or script, so the page must make that impossible, not merely avoided.
- Building the server must not need Node: `cargo build` is the whole install today, and the
  people who build it should not need a JavaScript toolchain they never use.

The options were a hand-written page with no build step (nothing to install, but no type checking
and hard to grow), a typed app whose bundle is built during `cargo build` (needs Node for every
build), pages rendered by the server (more server code, awkward for live panes, thrown away at
M5), or a typed app whose built output is committed and embedded.

## Decision

**A TypeScript app in `web/viewer`, built output committed and embedded in the binary.**

- The source lives in `web/viewer/src`: TypeScript with no UI framework and no runtime
  dependency. Markup is built only through a tiny helper, `h(tag, props, ...children)`, which makes
  text nodes from strings and creates only allow-listed elements (plain content and form controls)
  with allow-listed attributes set by `setAttribute` (no URL, style or event-handler attribute,
  conservative `id` and `name` values, no `javascript:` value). A source scan fails the tests if
  the source ever contains a way to turn a string into markup or code (`innerHTML`,
  `insertAdjacentHTML`, `document.write`, `DOMParser`, `eval`, `Function(` and the like), assigns
  a location or URL property, reads cookies, uses storage outside one named module, or creates
  elements outside the helper.
- Three development dependencies, pinned to exact versions by `package.json` and the committed
  `package-lock.json`: `typescript` (type checking), `esbuild` (bundling) and `vitest` (tests).
  `web/viewer/.npmrc` pins the public registry (`https://registry.npmjs.org/`), and a test fails if
  any package in the lockfile resolves from anywhere else.
- `npm run build` bundles the app deterministically (no timestamps, no source maps, no absolute
  paths) into `crates/stigmer-api/assets/viewer/` (`index.html`, `app.js`, `app.css`), and
  those files are committed. `stigmer-api` embeds them with `include_bytes!`.
- **A CI drift check** (the `viewer` job) runs `npm run check`, which rebuilds into a temporary
  directory and fails on any byte difference, so the committed bundle is always what its source
  builds.
- `stigmerd` serves the page at `/` and its files at `/viewer/app.js` and `/viewer/app.css`, behind
  the same peer guard, host guard and body limits as every other route. API routes stay under
  `/v1`; an unknown `/v1` path is still the JSON 404, and other unknown paths and wrong methods
  get the existing 404 and 405. Each file has a strong `ETag` (the sha256 of its bytes) and
  `Cache-Control: no-cache`, so a reload is a 304.
- Every answer from the viewer routes (200, 304, and `HEAD`) carries exactly:
  - `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`
  - `X-Content-Type-Options: nosniff`
  - `Referrer-Policy: no-referrer`

  The 404 for an unknown path and the 405 for a wrong method on a viewer path are not viewer
  answers: they come from the router's shared JSON fallbacks, like any other route's, and do not
  carry these headers.
- Node is needed only to change the viewer, never to build or run the server.

**Rules kept now for a native app later** (design section 10). The viewer may later ship inside a
native shell (Tauri, in a separate repository). To keep that cheap:

- The viewer takes the server address as a setting and defaults to its own origin; it does not
  assume it was served by the server it talks to.
- Sign-in state sits behind a small interface: in the browser it is the server's session cookie
  (the page never holds the credential); in a native app it is the credential in the operating
  system's keychain, supplied by the shell.
- It uses only standard browser features (`fetch`, standard storage), so any web view can run it.
- The built bundle is to be attached to each release as a file with a checksum, so another
  repository can embed an exact version. This is deferred to task V7: no workflow does it yet.

## Consequences

- `cargo build` needs no Node, and the bundle in the binary can be audited: it is committed, it is
  plain (unminified) JavaScript, and CI proves it matches its source.
- A change to the viewer commits generated files as well as source: edit `web/viewer/src`, run
  `npm run build`, commit both. A pull request that forgets fails the `viewer` job.
- The supply-chain surface is three pinned development dependencies and what they pull in, used
  only at build and test time; nothing from npm runs in the browser except our own bundle. Only
  two packages in the tree declare install scripts: `esbuild` (its `postinstall` checks its
  native binary, which also ships as an ordinary optional package per platform, so the build works
  when an npm configuration skips install scripts) and `fsevents`, an optional macOS-only
  dependency of the test runner. Installs read the registry from `web/viewer/.npmrc`, so a
  developer's own npm configuration cannot put another registry's addresses into the committed
  lockfile, and a test checks that it has not.
- Inline scripts, inline styles, `style` attributes and event-handler attributes are impossible by
  policy, not by convention. Later UI code must use the stylesheet and `addEventListener`.
- `connect-src 'self'` and `frame-ancestors 'none'` mean the page talks only to the server that
  served it and cannot be framed. A native app, or a viewer on a different origin, needs an
  explicit later decision (and, if the server must accept a web view's origin, an opt-in server
  setting, off by default).
- Serving `/` gives the root path a meaning it did not have; any later page or file the viewer
  needs goes under `/viewer/` so API and viewer paths cannot collide.
