// Screens that show a secret: a new invite in Manage, a new token after joining. Playwright takes
// no screenshot of a failure here (it could show the secret), and every check that a secret is
// gone names where it looked, never the secret.
import { BOARD, expect, expectAbsent, failedRequest, researchBoard, signIn, test } from "./harness";

test.use({ screenshot: "off" });

test.beforeEach(({ expectConsole }) => {
  expectConsole(failedRequest(401));
});

test("a board admin manages members, creates an invite whose secret is gone after Done, and sees the tokens", async ({
  page,
  startServer,
}) => {
  const { server, alice } = await researchBoard(startServer);
  await signIn(page, server, alice);
  await page.getByRole("button", { name: "Manage" }).click();
  const manage = page.getByRole("region", { name: "Manage board research" });

  const members = manage.getByRole("list", { name: "Members" }).getByRole("listitem");
  await expect(members).toHaveCount(2);
  await expect(members.filter({ hasText: "alice" })).toContainText("admin");
  await expect(members.filter({ hasText: "bob" })).toContainText("member");
  await expect(members.filter({ hasText: "bob" })).toContainText("agent");

  const tokens = manage.getByRole("list", { name: "Tokens" }).getByRole("listitem");
  await expect(tokens).toHaveCount(2);
  await expect(tokens.filter({ hasText: "bob" })).toContainText("active");

  await manage.getByLabel("Who it is for").selectOption({ label: "an agent" });
  await manage.getByRole("button", { name: "Create invite" }).click();
  const box = manage.getByLabel("New invite (shown once)");
  await expect(box).toBeVisible();
  const invite = await box.inputValue();
  expect(invite.startsWith("stgi1_")).toBe(true);
  // The secret is only in the box's value: never in the markup.
  expectAbsent(await page.content(), invite, "the page's markup");
  await manage.getByRole("button", { name: "Done" }).click();
  await expect(box).toHaveCount(0);
  const values = await page.locator("input, textarea").evaluateAll((els) => els.map((e) => (e as HTMLInputElement).value));
  expectAbsent(values.join("\n"), invite, "the page's fields");
  expectAbsent(await page.content(), invite, "the page's markup");

  // The invite works: an agent joins with it, and the new member shows after Refresh.
  await server.join(invite, "agent-c");
  await manage.getByRole("button", { name: "Refresh" }).click();
  await expect(members.filter({ hasText: "agent-c" })).toContainText("agent");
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
  expectAbsent(await page.content(), token, "the page's markup");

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
