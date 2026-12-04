// Boards, members, invites and tokens: what an admin can do and what a member does not see.
import { BOARD, expect, failedRequest, researchBoard, signIn, test } from "./harness";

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
  expect(await page.content()).not.toContain(invite);
  await manage.getByRole("button", { name: "Done" }).click();
  await expect(box).toHaveCount(0);
  const values = await page.locator("input, textarea").evaluateAll((els) => els.map((e) => (e as HTMLInputElement).value));
  expect(values.join("\n")).not.toContain(invite);
  expect(await page.content()).not.toContain(invite);

  // The invite works: an agent joins with it, and the new member shows after Refresh.
  await server.join(invite, "agent-c");
  await manage.getByRole("button", { name: "Refresh" }).click();
  await expect(members.filter({ hasText: "agent-c" })).toContainText("agent");
});

test("a member sees no Manage view and no archive button", async ({ page, startServer }) => {
  const { server, bob } = await researchBoard(startServer);
  await signIn(page, server, bob);
  await expect(page.getByRole("heading", { name: "board research", level: 1 })).toBeVisible();
  await expect(page.getByRole("navigation", { name: "Channels" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Manage" })).toHaveCount(0);
  await expect(page.getByRole("navigation", { name: "Board view" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Archive board" })).toHaveCount(0);
});

test("the instance admin archives a board from the whole-server screen", async ({ page, startServer }) => {
  const { server, bob } = await researchBoard(startServer);
  await signIn(page, server, server.instanceToken ?? "");
  await expect(page.getByRole("heading", { name: "whole server", level: 1 })).toBeVisible();
  const boards = page.getByRole("list", { name: "Boards" }).getByRole("listitem");
  const research = boards.filter({ hasText: BOARD });
  await expect(research).toContainText("active");
  // main cannot be archived, so it has no button.
  await expect(boards.filter({ hasText: "main" }).getByRole("button", { name: "Archive board" })).toHaveCount(0);

  await research.getByRole("button", { name: "Archive board" }).click();
  const confirm = page.getByRole("alertdialog", { name: "Archive board research?" });
  await expect(confirm.getByRole("button", { name: "Archive board" })).toBeDisabled();
  await confirm.getByLabel("Type research to confirm").fill(BOARD);
  await confirm.getByRole("button", { name: "Archive board" }).click();
  await expect(page.getByText("Board research archived.")).toBeVisible();
  await expect(research).toContainText("archived");

  const listed = JSON.parse(await server.ok(["--json", "boards", "list"], { token: server.instanceToken ?? "" }));
  expect(listed.boards).toContainEqual(expect.objectContaining({ id: BOARD, archived: true }));
  // The member's token was revoked with it.
  const refused = await server.cli(["read", "research/"], { token: bob, board: BOARD });
  expect(refused.code).toBe(6);
});

test("a board admin who archives their own board is signed out with the reason", async ({ page, startServer }) => {
  const { server, alice } = await researchBoard(startServer);
  await signIn(page, server, alice);
  await page.getByRole("banner").getByRole("button", { name: "Archive board" }).click();
  const confirm = page.getByRole("alertdialog", { name: "Archive board research?" });
  await expect(confirm).toContainText("so you will be signed out");
  await confirm.getByLabel("Type research to confirm").fill(BOARD);
  await confirm.getByRole("button", { name: "Archive board" }).click();

  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveText(
    "Board research was archived. Its member and bridge tokens were revoked, and nobody can sign in to an archived board on this page, so you are signed out.",
  );
  // The admin's token is kept and still reads with the CLI, but no session starts for the board.
  expect((await server.cli(["read", "research/"], { token: alice, board: BOARD })).code).toBe(0);
  await page.getByLabel("Token").fill(alice);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toContainText("That token is not valid");
});
