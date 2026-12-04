// Boards, members and tokens: what an admin can do and what a member does not see. Creating an
// invite is in secret-screens.spec.ts, which takes no failure screenshots.
import { BOARD, expect, failedRequest, researchBoard, type Server, signIn, test } from "./harness";
import type { Page } from "@playwright/test";

test.beforeEach(({ expectConsole }) => {
  expectConsole(failedRequest(401));
});

/** Opens Manage, signed in as the board admin; returns the Manage region. */
async function openManage(page: Page, server: Server, token: string) {
  await signIn(page, server, token);
  await page.getByRole("button", { name: "Manage" }).click();
  return page.getByRole("region", { name: "Manage board research" });
}

test("removing a member asks first, then their token is refused", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  const manage = await openManage(page, server, alice);
  const bobItem = manage.getByRole("list", { name: "Members" }).getByRole("listitem").filter({ hasText: "bob" });
  await bobItem.getByRole("button", { name: "Remove" }).click();

  const confirm = page.getByRole("alertdialog", { name: "Remove bob from board?" });
  await expect(confirm).toContainText("Every token they have on this board is revoked at once");
  await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
  // Nothing has happened yet.
  expect((await server.cli(["read", "research/"], { token: bob, board: BOARD })).code).toBe(0);

  await confirm.getByRole("button", { name: "Remove member" }).click();
  await expect(page.getByText("bob was removed from the board. Their tokens were revoked.")).toBeVisible();
  await expect(confirm).toHaveCount(0);
  await expect(bobItem).toHaveCount(0);
  expect((await server.cli(["read", "research/"], { token: bob, board: BOARD })).code).toBe(6);
  const members = JSON.parse(await server.ok(["--json", "members", "list"], { token: alice, board: BOARD }));
  expect(members.members.map((m: { name: string }) => m.name)).toEqual(["alice"]);
});

test("revoking a token asks first, then the token is refused", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  const manage = await openManage(page, server, alice);
  const bobToken = manage.getByRole("list", { name: "Tokens" }).getByRole("listitem").filter({ hasText: "bob" });
  await expect(bobToken).toContainText("active");
  await bobToken.getByRole("button", { name: "Revoke" }).click();

  const confirm = page.getByRole("alertdialog", { name: /^Revoke token \S+ of bob\?$/ });
  await expect(confirm).toContainText("It stops working at once");
  await expect(confirm.getByRole("button", { name: "Cancel" })).toBeFocused();
  expect((await server.cli(["read", "research/"], { token: bob, board: BOARD })).code).toBe(0);

  await confirm.getByRole("button", { name: "Revoke token" }).click();
  await expect(page.getByText(/^Token \S+ revoked\.$/)).toBeVisible();
  await expect(bobToken).toContainText("revoked");
  expect((await server.cli(["read", "research/"], { token: bob, board: BOARD })).code).toBe(6);
  // The admin's own token is untouched.
  expect((await server.cli(["read", "research/"], { token: alice, board: BOARD })).code).toBe(0);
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
