// Shared helpers for the browser tests: real stigmerd servers on ephemeral loopback ports with
// throwaway data directories, the stigmer CLI as a second client, and a page fixture that fails a
// test on any console error or page error it did not expect.
//
// Nothing here sleeps: every wait is on a condition (a line printed, a process ending), and
// timeouts are upper bounds only. Secrets (tokens, invites) are passed around in variables and
// never printed: failure messages name the command and its exit code, not its output, whenever
// that output could hold one.

import { type ChildProcess, execFile, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { test as base, expect, type ConsoleMessage, type Page } from "@playwright/test";

const REPO = resolve(fileURLToPath(new URL("../../..", import.meta.url)));
/** Upper bound for a server to print its listening line, or a CLI command to finish. */
const START_TIMEOUT_MS = 20_000;

function binary(env: string, name: string): string {
  const path = process.env[env] ?? join(REPO, "target", "debug", name);
  if (!existsSync(path)) {
    throw new Error(`${name} not found at ${path}: run cargo build -p stigmerd -p stigmer-cli in the repository root, or set ${env}`);
  }
  return path;
}

export const stigmerdBin = (): string => binary("STIGMERD_BIN", "stigmerd");
export const stigmerBin = (): string => binary("STIGMER_BIN", "stigmer");

export interface Run {
  code: number;
  stdout: string;
  stderr: string;
}

/** Runs a program to its end with exactly `env` (plus PATH), never through a shell. */
function run(bin: string, args: string[], env: Record<string, string>, input?: string): Promise<Run> {
  return new Promise((done, fail) => {
    const child = execFile(
      bin,
      args,
      { env: { PATH: process.env["PATH"] ?? "/usr/bin:/bin", ...env }, timeout: START_TIMEOUT_MS, maxBuffer: 4 * 1024 * 1024 },
      (error, stdout, stderr) => {
        if (error !== null && typeof error.code !== "number") {
          fail(new Error(`${args[0] ?? bin} did not finish: ${error.message.split("\n")[0] ?? ""}`));
          return;
        }
        done({ code: error === null ? 0 : Number(error.code), stdout, stderr });
      },
    );
    child.stdin?.end(input ?? "");
  });
}

export type Mode = "local" | "network";

/** Every server still running, killed if the test process ends without stopping them. */
const running = new Set<ChildProcess>();
process.on("exit", () => {
  for (const child of running) child.kill("SIGKILL");
});

/** Stops `child` (SIGTERM, then SIGKILL after 5 s) and waits until it has exited. */
async function stopChild(child: ChildProcess, exited: Promise<void>): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return;
  child.kill("SIGTERM");
  const hard = setTimeout(() => child.kill("SIGKILL"), 5_000);
  await exited;
  clearTimeout(hard);
}

export interface StartOptions {
  /** The server binary; stigmerdBin() when absent. */
  bin?: string;
  /** Upper bound for the listening line, in ms. */
  startTimeoutMs?: number;
}

/** Whose credentials a CLI run uses, and on which board (main when absent). */
export interface Who {
  /** A token (network mode), passed as STIGMER_TOKEN. */
  token?: string;
  /** A name (local mode), passed as STIGMER_AS. */
  as?: string;
  board?: string;
}

/** A running stigmerd with its own data directory, and a CLI home of its own. */
export class Server {
  readonly url: string;
  /** Network mode only: printed once by `stigmerd admin enable-auth`. */
  readonly instanceToken: string | null;
  private constructor(
    private readonly child: ChildProcess,
    private readonly exited: Promise<void>,
    private readonly dir: string,
    url: string,
    instanceToken: string | null,
    /** Everything the server wrote to stderr, for a failure report (it never logs a secret). */
    readonly log: () => string,
  ) {
    this.url = url;
    this.instanceToken = instanceToken;
  }

  /**
   * Starts a server on 127.0.0.1 with an ephemeral port (never 7878). `options` exist for the
   * harness's own test: another binary, and a shorter wait for the listening line.
   */
  static async start(mode: Mode, extraArgs: string[] = [], options: StartOptions = {}): Promise<Server> {
    const bin = options.bin ?? stigmerdBin();
    const dir = await mkdtemp(join(tmpdir(), "stigmer-viewer-e2e-"));
    const data = join(dir, "data");
    let instanceToken: string | null = null;
    let started: { child: ChildProcess; exited: Promise<void> } | null = null;
    try {
      if (mode === "network") {
        const out = await run(bin, ["admin", "enable-auth", "--data-dir", data], {});
        instanceToken = /^instance token: (\S+)$/m.exec(out.stdout)?.[1] ?? null;
        if (out.code !== 0 || instanceToken === null) throw new Error(`stigmerd admin enable-auth failed with exit ${out.code}`);
      }
      const child = spawn(bin, ["serve", "--bind", "127.0.0.1:0", "--data-dir", data, ...extraArgs], {
        stdio: ["ignore", "pipe", "pipe"],
      });
      running.add(child);
      const exited = new Promise<void>((done) =>
        child.once("exit", () => {
          running.delete(child);
          done();
        }),
      );
      started = { child, exited };
      let err = "";
      child.stderr?.on("data", (chunk: Buffer) => {
        err += chunk.toString();
      });
      const url = await new Promise<string>((done, fail) => {
        let out = "";
        const timer = setTimeout(
          () => fail(new Error("stigmerd printed no listening line in time")),
          options.startTimeoutMs ?? START_TIMEOUT_MS,
        );
        child.stdout?.on("data", (chunk: Buffer) => {
          out += chunk.toString();
          const match = /^listening on (http:\/\/127\.0\.0\.1:\d+)/m.exec(out);
          if (match?.[1] !== undefined) {
            clearTimeout(timer);
            done(match[1]);
          }
        });
        child.once("error", (error) => {
          clearTimeout(timer);
          fail(error);
        });
        child.once("exit", (code) => {
          clearTimeout(timer);
          fail(new Error(`stigmerd exited early with code ${code}: ${err.slice(-500)}`));
        });
      });
      // Keep draining, so a full pipe never blocks the server.
      child.stdout?.resume();
      return new Server(child, exited, dir, url, instanceToken, () => err);
    } catch (error) {
      // A server that never said where it listens is stopped, and gone, before its data goes.
      if (started !== null) await stopChild(started.child, started.exited);
      await rm(dir, { recursive: true, force: true });
      throw error;
    }
  }

  /** Stops the server and removes its data directory and CLI home. */
  async stop(): Promise<void> {
    await stopChild(this.child, this.exited);
    await rm(this.dir, { recursive: true, force: true });
  }

  /**
   * `stigmer <args>` against this server, as `token`'s holder (network mode) or under `as`
   * (local mode), on `board` (default main). The CLI's home is this server's, so nothing is read
   * from or written to the real one.
   */
  cli(args: string[], who: Who = {}, input?: string): Promise<Run> {
    const env: Record<string, string> = {
      HOME: join(this.dir, "home"),
      XDG_CONFIG_HOME: join(this.dir, "home", ".config"),
      STIGMER_URL: this.url,
      STIGMER_BOARD: who.board ?? "main",
    };
    if (who.token !== undefined) env["STIGMER_TOKEN"] = who.token;
    if (who.as !== undefined) env["STIGMER_AS"] = who.as;
    return run(stigmerBin(), args, env, input);
  }

  /** Like cli(), but fails the test unless the command exits 0; returns its stdout. */
  async ok(args: string[], who: Who = {}): Promise<string> {
    const out = await this.cli(args, who);
    // Never print the output: some commands print a secret (invite create).
    expect(out.code, `stigmer ${args[0] ?? ""} ${args[1] ?? ""} exit code`).toBe(0);
    return out.stdout;
  }

  /** Posts a new thread through the CLI and returns its id. */
  async post(channel: string, text: string, who: Who, labels: string[] = []): Promise<string> {
    const out = JSON.parse(await this.ok(["--json", "post", channel, text, ...labels.flatMap((l) => ["--label", l])], who));
    return out.message.id as string;
  }

  /** An invite into `board`, made with the instance token through the CLI. */
  async invite(board: string, kind: "human" | "agent" | "bridge", role: "admin" | "member" | "bridge"): Promise<string> {
    const out = await this.ok(["invite", "create", "--kind", kind, "--role", role], { token: this.adminToken(), board });
    const invite = /^invite: (\S+)$/m.exec(out)?.[1];
    if (invite === undefined) throw new Error("invite create printed no invite line");
    return invite;
  }

  /**
   * Redeems an invite over HTTP and returns the new token. The CLI's join saves its token without
   * printing it, and a test needs the token itself to paste into the page.
   */
  async join(invite: string, name: string): Promise<string> {
    const res = await fetch(`${this.url}/v1/join`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ invite, name }),
    });
    expect(res.status, "join status").toBe(201);
    return ((await res.json()) as { token: string }).token;
  }

  /** A new member of `board` and their token: an invite made by the CLI, redeemed over HTTP. */
  async member(board: string, name: string, kind: "human" | "agent" = "human", role: "admin" | "member" = "member"): Promise<string> {
    return this.join(await this.invite(board, kind, role), name);
  }

  /** Creates a board with the instance token through the CLI. */
  async createBoard(name: string): Promise<void> {
    await this.ok(["boards", "create", name], { token: this.adminToken() });
  }

  private adminToken(): string {
    if (this.instanceToken === null) throw new Error("local mode has no instance token");
    return this.instanceToken;
  }
}

/** Console lines the browser itself writes for a failed request with this status. */
export const failedRequest = (status: number): RegExp =>
  new RegExp(`^Failed to load resource: the server responded with a status of ${status}\\b`);

type Fixtures = {
  /**
   * Allows console errors matching `pattern` in this test. Every page of the test's context is
   * watched, and any other console error, or any uncaught page error, fails the test at its end.
   */
  expectConsole: (pattern: RegExp) => void;
  /** Servers started with startServer are stopped after the test, pass or fail. */
  startServer: (mode: Mode, extraArgs?: string[], options?: StartOptions) => Promise<Server>;
};

export const test = base.extend<Fixtures>({
  expectConsole: [
    async ({ context }, use) => {
      const allowed: RegExp[] = [];
      const unexpected: string[] = [];
      const watch = (page: Page): void => {
        page.on("console", (msg: ConsoleMessage) => {
          if (msg.type() !== "error") return;
          const text = msg.text();
          if (!allowed.some((p) => p.test(text))) unexpected.push(`console error: ${text}`);
        });
        page.on("pageerror", (err) => unexpected.push(`page error: ${err.message}`));
      };
      context.pages().forEach(watch);
      context.on("page", watch);
      await use((pattern) => allowed.push(pattern));
      expect(unexpected, "unexpected console or page errors").toEqual([]);
    },
    { auto: true },
  ],
  startServer: async ({ context }, use, info) => {
    const started: Server[] = [];
    await use(async (mode, extraArgs, options) => {
      const server = await Server.start(mode, extraArgs, options);
      started.push(server);
      return server;
    });
    // Pages first: a page left open would see its live connection refused once its server stops.
    for (const page of context.pages()) await page.close();
    if (info.status !== info.expectedStatus) {
      for (const s of started) await info.attach("stigmerd stderr", { body: s.log(), contentType: "text/plain" });
    }
    await Promise.all(started.map((s) => s.stop()));
  },
});

export { expect };

/**
 * Fails unless `secret` is absent from `text`. The failure names `what` only: an ordinary
 * not.toContain would print the secret, and the text around it, in the failure message.
 */
export function expectAbsent(text: string, secret: string, what: string): void {
  expect(text.includes(secret), `a secret was found in ${what}`).toBe(false);
}

/** The board researchBoard() creates. */
export const BOARD = "research";

/** The name of the session cookie the server sets (ADR 0018). */
export const SESSION_COOKIE = "__Host-stigmer_session";

/** Whether the page's browser context holds a session cookie. */
export async function hasSessionCookie(page: Page): Promise<boolean> {
  return (await page.context().cookies()).some((c) => c.name === SESSION_COOKIE);
}

/**
 * A network-mode server with board `research`: alice, a person and its admin; bob, an agent
 * member. Their tokens come from invites the CLI made.
 */
export async function researchBoard(startServer: Fixtures["startServer"]): Promise<{ server: Server; alice: string; bob: string }> {
  const server = await startServer("network");
  await server.createBoard(BOARD);
  const alice = await server.member(BOARD, "alice", "human", "admin");
  const bob = await server.member(BOARD, "bob", "agent", "member");
  return { server, alice, bob };
}


/**
 * Presses Tab until `target` has the focus (at most `max` presses), so a test moves through the
 * page the way a keyboard user does.
 */
export async function tabTo(page: Page, target: ReturnType<Page["locator"]>, max = 40): Promise<void> {
  for (let i = 0; i < max; i++) {
    if (await target.evaluate((el) => el === document.activeElement)) return;
    await page.keyboard.press("Tab");
  }
  throw new Error(`focus did not reach the target within ${max} Tab presses`);
}

/** Signs in on the sign-in screen by typing `token` and pressing Sign in. */
export async function signIn(page: Page, server: Server, token: string): Promise<void> {
  await page.goto(server.url);
  await page.getByLabel("Token").fill(token);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
}
