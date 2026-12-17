# Contributing and workflow

This is the working agreement for the repo. It is short on purpose.

## Reporting issues

Open an issue with the bug report or feature request form. For a bug, include the version or commit, the commands you ran and the output; remove any tokens or invites first. Check [docs/roadmap.md](docs/roadmap.md) before asking for a feature: it may already be planned. Security problems go through [SECURITY.md](SECURITY.md), never a public issue.

## Branches

| Branch | Purpose | Lifetime |
|---|---|---|
| `main` | Always green and releasable. Nothing is committed to it directly. | permanent |
| `<type>/m<N>-t<NN>-<slug>` | One task from the milestone plan, for example `feat/m2-t01-audit-in-transaction`. One pull request per task. | until its PR is merged |

Types: `feat`, `fix`, `refactor`, `test`, `docs`, `chore`, `ci`. Slugs are lowercase kebab-case. Only these names are accepted by `scripts/dev/wt`.

## Worktrees

Every task is built in its own worktree under `.worktrees/` (git-ignored), branched from `main` (or from the previous task's branch only when that task's PR is not merged yet and the next one depends on it). The main checkout stays on `main` and is never edited by hand.

```
scripts/dev/wt new feat/m2-t01-audit-in-transaction [base]  # branch + worktree from the current branch, or from base
scripts/dev/tidy                              # dry run: list stale worktrees and merged branches
scripts/dev/tidy --apply                      # prune them
```

## Pull requests: one per task

Each task is pushed on its own branch and opened as its own small pull request; the next task starts when the previous PR is merged. A PR description says what the one task does, how it was tested, which rulings were made and the review result. A milestone's design and plan are not PRs of their own: they ride in the first task's PR. After a PR merges, run `scripts/dev/tidy --apply`.

### Screenshots for anything a person sees

A pull request that adds or changes something a person looks at (a screen of the web viewer, its layout, colours or text, or a changed page served by the server) must show it: attach screenshots to the pull request, as a comment or in the description. Show the real thing, not a drawing: build it, run it against a real server and capture the page (headless Chrome works: `--headless=new --screenshot=out.png --window-size=1000,700 <url>`). Show light and dark mode and a narrow window when the change affects them, and the empty, error and signed-out states when they exist. Say what the screenshot does not show (fake data, a stubbed state). Attach with `gh pr comment <number> --attach './shot.png#what it shows'`. A pull request with no visible change says so in one line. Changes to the output of the command-line tool are not screenshots; show the text output instead.

## Review and merge

Every pull request must pass the CI checks before it merges. [.github/CODEOWNERS](.github/CODEOWNERS) names the reviewer for every file, and GitHub requests that review automatically. While the project has a single maintainer, no approving review is required; the maintainer may merge their own pull requests, and an independent review by another agent or person is still expected before one is opened. If outside contributors join, branch protection will start requiring one approval. The pull request template asks for what changed and why, how it was tested, and the rulings and review result.

Run `scripts/dev/tidy --apply` after every merged PR. It only removes branches that are fully merged and worktrees that are clean, and it never touches `main`.

## Commits

- Conventional Commits: `type(scope): summary`. Types: `feat`, `fix`, `refactor`, `test`, `docs`, `chore`, `ci`, `perf`, `build`. The scope is optional and names the crate or area: `core`, `store`, `store-conformance`, `store-sqlite`, `store-postgres`, `api`, `server`, `cli`, `sdk`, `e2e`, `skill`, `workspace`, `docs`, `adr`, `design`, `readme`, `ci`. Summary is imperative, lowercase, no trailing period, at most 72 characters.
- Pull requests are checked by `.github/workflows/pr-checks.yml`, which runs `scripts/ci/check-branch-name.sh` (branch names, as above) and `scripts/ci/check-commit-messages.sh` (every commit subject must match `^(feat|fix|refactor|test|docs|chore|ci|perf|build)(\([a-z0-9-]+\))?!?: .{1,72}$`). Run them locally before pushing.
- One logical change per commit. Tests and the code they cover go in the same commit.
- A task PR merges into `main` with a merge commit so each task stays visible in history; a release is tagged `v0.<N>.0` on the merge commit that completes the milestone.

## Definition of done for a task

1. Tests written first, seen failing, then passing.
2. `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` all pass; `cargo deny check` passes.
3. No `unsafe`, no `unwrap()` or `expect()` in non-test code unless the invariant is documented on that line. `stigmer-store-conformance` is test-support code whose assertion mechanism is panicking through the `ok` and `fail` helpers in `support.rs`, so this rule applies to product code, not to that crate's assertions.
4. Reviewed (spec compliance and code quality) before merge.

Coding agents: see [AGENTS.md](AGENTS.md) for the extra rules that apply to you.

## Principles

- **YAGNI and DRY.** Build what the milestone needs. Extract on the third repetition, not the second.
- **Make invalid states unrepresentable.** Validate in constructors; domain types in `stigmer-core` cannot hold bad values.
- **Boundaries with traits.** Storage sits behind `Store`; backends are tested by one shared conformance suite.
- **Errors are values.** Library crates return typed errors (`thiserror`); only binaries print them.
- **No I/O in `stigmer-core`.** Pure logic is unit-tested without a runtime. The only I/O in core is `stigmer_core::now_ms`; everything else takes time as a parameter.
- **Decisions are written down.** Anything that changes the design goes in `docs/adr/NNNN-title.md` (context, decision, consequences) in the same branch that makes the change. See [docs/adr/](docs/adr/README.md) for the index and the template.
- **Small public surface.** Items are private unless another crate needs them.

## Changing the web viewer

The board viewer's source is in `web/viewer/src`; `stigmerd` embeds the built files committed under `crates/stigmer-api/assets/viewer` ([ADR 0019](docs/adr/0019-viewer-served-by-stigmerd.md)), so building the server never needs Node. To change the viewer you need Node 20.19 or later (or 22.12 or later). `web/viewer/.npmrc` pins the public npm registry, and a test fails if `package-lock.json` resolves a package from anywhere else:

```sh
cd web/viewer
npm ci
npm run typecheck && npm test
npm run build      # regenerates crates/stigmer-api/assets/viewer
```

Commit the source and the regenerated files together. CI's `viewer` job runs `npm run check`, which rebuilds and fails if the committed files differ from what the source builds.

Dependabot opens weekly update PRs for the Cargo crates, the GitHub Actions, the SDK's npm packages and the viewer's, and the weekly `audit` workflow runs `cargo deny` and `npm audit` on both npm lockfiles against the public registry. `scripts/ci/test-npm-watch.sh` (run on every PR) fails if a tracked `package-lock.json` is missing from either.

The browser tests in `web/viewer/e2e` drive the viewer in Google Chrome against real `stigmerd` processes (each test starts its own on a free loopback port with a throwaway data directory) and use the `stigmer` CLI as a second client. They use the Chrome already installed on the machine (Playwright's `chrome` channel), so `npm ci` downloads no browser. Build the binaries first; they embed the committed bundle, so run `npm run build` and rebuild them after changing the viewer:

```sh
cargo build -p stigmerd -p stigmer-cli    # from the repository root
cd web/viewer
npm run e2e        # STIGMERD_BIN and STIGMER_BIN point elsewhere if needed
```

A test fails on any console error or page error it did not declare. CI's `viewer-e2e` job runs them and keeps only the screenshots of a failed run as an artifact.

Traces are off by default, because a trace records every request, cookie and typed value, including the throwaway tokens and invites the tests use. When debugging locally, turn them on for one run (`npm run e2e -- --trace retain-on-failure`, then `./node_modules/.bin/playwright show-trace <file>`), and never upload or attach a trace. For the same reason there is no HTML report, the failure notes Playwright writes next to a failed test (`error-context.md`, which holds a text snapshot of the page) are not uploaded, the tests that put a secret on the screen (`e2e/secret-screens.spec.ts`) take no failure screenshots, and a check that a secret is gone (`expectAbsent`) never prints it.

## Getting a local Postgres for tests

The `stigmer-store-postgres` tests need a Postgres 17 database they may create schemas in. On macOS with Homebrew:

```sh
brew install postgresql@17
```

Start it as the install output describes (as a background service, or in a terminal), then create the test database and run the tests:

```sh
createdb stigmer_test
STIGMER_TEST_DATABASE_URL=postgres://localhost/stigmer_test cargo test -p stigmer-store-postgres
```

Each test creates its own schema and drops it afterwards. Without `STIGMER_TEST_DATABASE_URL` the Postgres tests print `SKIPPED` and pass locally, but fail when the `CI` variable is set: that is deliberate, so CI never goes green without running them. CI provides its own Postgres container, Postgres 18 at present (the `postgres` job in `.github/workflows/ci.yml` says which major and why); the tests also pass on 17.

Outside `stigmer-store-postgres`, a test that needs Postgres (a database, or the Postgres binaries for a throwaway server) lives in a module named `with_postgres`. CI's `check` job, which has no database, skips tests by that name, and its `postgres` job runs exactly those, for the whole workspace. The Postgres test helpers of stigmerd (`crates/stigmerd/tests/common/pg.rs`) and of the CLI crate (`crates/stigmer-cli/tests/common/pg.rs`) both fail any test that calls them from another module, so a misnamed test fails on the first run instead of breaking the `check` job.
