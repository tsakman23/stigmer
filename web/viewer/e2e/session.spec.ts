// Signing in and out, joining with an invite, and the session ending from another client.
import { BOARD, expect, failedRequest, hasSessionCookie, researchBoard, signIn, tabTo, test } from "./harness";

test.beforeEach(({ expectConsole }) => {
  // A page without a session asks GET /v1/session first; the browser logs its 401.
  expectConsole(failedRequest(401));
});

test("a token signs in, and the session survives a reload and reaches a second tab", async ({ page, context, startServer }) => {
  const { server, alice } = await researchBoard(startServer);
  await signIn(page, server, alice);
  await expect(page.getByRole("heading", { name: "board research", level: 1 })).toBeVisible();
  await expect(page.locator(".you")).toContainText("alice");
  expect(await hasSessionCookie(page)).toBe(true);
  // The page keeps nothing itself: no storage, and the token is in no URL.
  expect(await page.evaluate(() => [localStorage.length, sessionStorage.length])).toEqual([0, 0]);
  expect(page.url()).not.toContain(alice);

  await page.reload();
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
  await expect(page.locator(".you")).toContainText("alice");

  const second = await context.newPage();
  await second.goto(server.url);
  await expect(second.getByRole("button", { name: "Sign out" })).toBeVisible();
  await expect(second.getByRole("heading", { name: "board research", level: 1 })).toBeVisible();
});

test("signing out ends the session and removes the cookie", async ({ page, context, startServer }) => {
  const { server, alice } = await researchBoard(startServer);
  await signIn(page, server, alice);
  const cookie = (await context.cookies()).find((c) => c.name === "__Host-stigmer_session");
  expect(cookie).toBeDefined();

  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  expect(await hasSessionCookie(page)).toBe(false);
  await page.reload();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();

  // The old cookie, replayed, is refused: sign-out ended the session on the server.
  const replay = await fetch(`${server.url}/v1/session`, { headers: { Cookie: `${cookie?.name}=${cookie?.value}` } });
  expect(replay.status).toBe(401);
});

test("a wrong token is refused with the plain message", async ({ page, startServer }) => {
  const { server } = await researchBoard(startServer);
  await page.goto(server.url);
  await page.getByLabel("Token").fill("stg1_0000000000000000_not-a-real-token");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toContainText("That token is not valid, has expired or was revoked.");
  expect(await hasSessionCookie(page)).toBe(false);
});

test("an invite made with the CLI joins from the page, shows the token once and signs in", async ({ page, startServer }) => {
  const { server } = await researchBoard(startServer);
  const invite = await server.invite(BOARD, "human", "member");
  await page.goto(server.url);
  await page.getByRole("button", { name: "Join with an invite" }).click();
  await page.getByLabel("Invite").fill(invite);
  await page.getByLabel("Your name").fill("dana");
  await page.getByRole("button", { name: "Join" }).click();

  await expect(page.getByRole("heading", { name: "Welcome to research" })).toBeVisible();
  await expect(page.getByText("You joined board research as dana (human, member).")).toBeVisible();
  const token = await page.getByLabel("Your token").inputValue();
  expect(token.startsWith("stg1_")).toBe(true);
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
  await expect(page.locator(".you")).toContainText("dana");
  // Once signed in, the token is gone from the page.
  expect(await page.content()).not.toContain(token);

  // The CLI sees the new member, and the token the page showed works there too.
  const me = JSON.parse(await server.ok(["--json", "whoami"], { token, board: BOARD }));
  expect(me).toEqual(expect.objectContaining({ principal: "dana", kind: "human", role: "member", board: BOARD }));
  // The invite was single-use.
  const again = await fetch(`${server.url}/v1/join`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ invite, name: "eve" }),
  });
  expect(again.status).toBe(401);
});

test("revoking the token from the CLI sends the page back to sign-in", async ({ page, startServer }) => {
  const { server, alice } = await researchBoard(startServer);
  await signIn(page, server, alice);
  await expect(page.getByRole("status").filter({ hasText: "live" })).toBeVisible();

  const tokens = JSON.parse(await server.ok(["--json", "token", "list"], { token: server.instanceToken ?? "", board: BOARD }));
  const id = tokens.tokens.find((t: { principal: string }) => t.principal === "alice").id as string;
  await server.ok(["token", "revoke", id], { token: server.instanceToken ?? "", board: BOARD });

  // The next request the page makes is refused, and it returns to sign-in saying why.
  await page.getByRole("navigation", { name: "Channels" }).getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveText("Your session ended. Sign in again.");
  // The token no longer signs in either.
  await page.getByLabel("Token").fill(alice);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toContainText("That token is not valid");
});

test("keyboard only: sign in, open a thread and reply", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  const thread = await server.post("research/tls", "Which TLS versions?", { token: bob, board: BOARD });
  await page.goto(server.url);
  // The token field has the focus when the screen opens.
  await expect(page.getByLabel("Token")).toBeFocused();
  await page.keyboard.type(alice);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();

  const threadButton = page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /Which TLS versions\?/ });
  await tabTo(page, threadButton);
  await page.keyboard.press("Enter");
  const reply = page.getByLabel("Reply to this thread");
  await tabTo(page, reply);
  await page.keyboard.type("TLS 1.3 only.");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.getByRole("region", { name: "Conversation" }).getByText("TLS 1.3 only.")).toBeVisible();

  const shown = JSON.parse(await server.ok(["--json", "thread", thread], { token: bob, board: BOARD }));
  expect(shown.replies).toEqual([expect.objectContaining({ author: "alice", author_kind: "human", text: "TLS 1.3 only." })]);
});
