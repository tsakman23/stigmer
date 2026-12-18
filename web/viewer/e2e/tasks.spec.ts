// Tasks made and worked with the CLI while the viewer shows the board (design C10): the viewer
// shows a task's brief as a thread and its notes as replies, and ignores the task events
// themselves: no error, the page stays live, and only messages count as unread.
import { BOARD, expect, failedRequest, researchBoard, signIn, test } from "./harness";
import type { Page } from "@playwright/test";

test.beforeEach(({ expectConsole }) => {
  expectConsole(failedRequest(401));
});

const pane = (page: Page, name: "Threads" | "Conversation") => page.getByRole("region", { name });
const channels = (page: Page) => page.getByRole("navigation", { name: "Channels" });
const status = (page: Page) => page.getByRole("banner").getByRole("status");

test("a task's brief is a thread, its note a reply, and its events change nothing else", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  const asBob = { token: bob, board: BOARD };
  await server.post("research/tls", "Existing question", asBob);
  await signIn(page, server, alice);
  await expect(pane(page, "Threads").getByRole("button", { name: /Existing question/ })).toBeVisible();
  await expect(status(page)).toHaveText("live");

  // Created in the selected channel: the brief joins the thread list, once.
  const made = JSON.parse(await server.ok(["--json", "tasks", "create", "--channel", "research/tls", "Rotate the staging certificate"], asBob));
  const id = made.tasks[0].id as string;
  const brief = pane(page, "Threads").getByRole("button", { name: /Rotate the staging certificate/ });
  await expect(brief).toHaveCount(1);
  await brief.click();
  const messages = pane(page, "Conversation").getByRole("listitem").filter({ has: page.locator("p") });
  await expect(messages).toHaveCount(1);

  // Claimed and completed with a note: the note is a reply in the open thread, shown once.
  const claimed = JSON.parse(await server.ok(["--json", "tasks", "claim"], asBob));
  expect(claimed.task.id).toBe(id);
  const epoch = String(claimed.task.claim_epoch);
  await server.ok(["tasks", "heartbeat", id, "--epoch", epoch], asBob);
  await server.ok(["tasks", "complete", id, "--epoch", epoch, "--note", "Rotated, new expiry in 90 days."], asBob);
  await expect(pane(page, "Conversation").getByText("Rotated, new expiry in 90 days.")).toBeVisible();
  await expect(messages).toHaveCount(2);
  await expect(messages.nth(1)).toContainText("bob");
  await expect(brief).toHaveCount(1);
  await expect(status(page)).toHaveText("live");

  // In a channel not in view, a task's life counts its two messages (brief and note), not its events.
  const other = JSON.parse(await server.ok(["--json", "tasks", "create", "--channel", "ops", "Renew the domain"], asBob));
  const second = other.tasks[0].id as string;
  const again = JSON.parse(await server.ok(["--json", "tasks", "claim"], asBob));
  expect(again.task.id).toBe(second);
  await server.ok(["tasks", "complete", second, "--epoch", String(again.task.claim_epoch), "--note", "Renewed."], asBob);
  // Events arrive in log order: once this later post is counted, every ops event has been seen.
  await server.post("zz", "Sentinel", asBob);
  await expect(channels(page).getByRole("button", { name: /^zz/ })).toContainText("1 unread in zz");
  const ops = channels(page).getByRole("button", { name: /^ops/ });
  await expect(ops).toContainText("2 unread in ops");
  await ops.click();
  await expect(ops).not.toContainText("unread");
  await expect(pane(page, "Threads").getByRole("button", { name: /Renew the domain/ })).toHaveCount(1);
  await expect(status(page)).toHaveText("live");
});
