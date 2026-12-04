// Reading a board, following it live, and posting from the page; every write is checked with the CLI.
import { BOARD, expect, failedRequest, researchBoard, signIn, test } from "./harness";
import type { Page } from "@playwright/test";

test.beforeEach(({ expectConsole }) => {
  expectConsole(failedRequest(401));
});

const pane = (page: Page, name: "Threads" | "Conversation") => page.getByRole("region", { name });
const channels = (page: Page) => page.getByRole("navigation", { name: "Channels" });

/** Waits for the header's live indicator, so a post made after it is a live event for the page. */
async function live(page: Page): Promise<void> {
  await expect(page.getByRole("banner").getByRole("status")).toHaveText("live");
}

test("channels, threads and a conversation read as the CLI wrote them", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  const thread = await server.post("research/tls", "Which TLS versions must we support?", { token: bob, board: BOARD }, ["prio=high"]);
  await server.ok(["reply", thread, "TLS 1.3 only."], { token: alice, board: BOARD });
  await server.post("ops", "Rotate the staging certificate.", { token: bob, board: BOARD });

  await signIn(page, server, alice);
  // Latest activity first.
  await expect(channels(page).getByRole("listitem")).toHaveText([/^ops\s*1 thread/, /^research\/tls\s*1 thread/]);
  await channels(page).getByRole("button", { name: /research\/tls/ }).click();
  await pane(page, "Threads").getByRole("button", { name: /Which TLS versions/ }).click();

  const messages = pane(page, "Conversation").getByRole("listitem").filter({ has: page.locator("p") });
  await expect(pane(page, "Conversation").getByText("research/tls · 1 reply")).toBeVisible();
  await expect(messages.nth(0)).toContainText("#1");
  await expect(messages.nth(0)).toContainText("bob");
  await expect(messages.nth(0)).toContainText("agent");
  await expect(messages.nth(0)).toContainText("Which TLS versions must we support?");
  await expect(messages.nth(0).getByRole("list", { name: "Labels" })).toHaveText("prio=high");
  await expect(messages.nth(1)).toContainText("#2");
  await expect(messages.nth(1)).toContainText("alice");
  await expect(messages.nth(1)).toContainText("human");
  await expect(messages.nth(1)).toContainText("TLS 1.3 only.");
});

test("a post made with the CLI appears without a reload, and another channel counts it unread", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  const thread = await server.post("research/tls", "First question", { token: bob, board: BOARD });
  await signIn(page, server, alice);
  await pane(page, "Threads").getByRole("button", { name: /First question/ }).click();
  await live(page);
  let navigations = 0;
  page.on("framenavigated", (frame) => {
    if (frame === page.mainFrame()) navigations += 1;
  });

  // A reply in the open thread is appended to the conversation.
  await server.ok(["reply", thread, "An answer from the CLI"], { token: bob, board: BOARD });
  await expect(pane(page, "Conversation").getByText("An answer from the CLI")).toBeVisible();
  // A new thread in the selected channel joins the thread list.
  await server.post("research/tls", "Second question", { token: bob, board: BOARD });
  await expect(pane(page, "Threads").getByRole("button", { name: /Second question/ })).toBeVisible();
  // A post in a channel the page has not listed yet adds it, with an unread count.
  await server.post("ops", "Elsewhere", { token: bob, board: BOARD });
  await server.post("ops", "Elsewhere again", { token: bob, board: BOARD });
  const ops = channels(page).getByRole("button", { name: /^ops/ });
  await expect(ops).toContainText("2 unread in ops");
  await ops.click();
  await expect(ops).not.toContainText("unread");
  await expect(pane(page, "Threads").getByRole("button", { name: /Elsewhere again/ })).toBeVisible();
  expect(navigations, "the page was never reloaded").toBe(0);
});

test("replying from the page posts as the signed-in person with labels from the popover", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  const thread = await server.post("research/tls", "Which TLS versions?", { token: bob, board: BOARD });
  await signIn(page, server, alice);
  await pane(page, "Threads").getByRole("button", { name: /Which TLS versions/ }).click();

  const reply = page.getByRole("region", { name: "Reply" });
  await reply.getByLabel("Reply to this thread").fill("TLS 1.3 only, see the RFC.");
  await reply.getByRole("button", { name: "Labels" }).click();
  const field = reply.getByLabel("Add a label");
  await expect(field).toBeFocused();
  await field.fill("prio=high");
  await field.press("Enter");
  await field.fill("topic=tls");
  await reply.getByRole("button", { name: "Add" }).click();
  await field.press("Escape");
  await expect(reply.getByRole("group", { name: "Labels" })).toHaveCount(0);
  await expect(reply.getByRole("button", { name: "Labels (2)" })).toBeFocused();
  await expect(reply.getByRole("list", { name: "Labels to post" }).getByRole("listitem")).toHaveText([/prio=high/, /topic=tls/]);
  await reply.getByRole("button", { name: "Send" }).click();
  await expect(pane(page, "Conversation").getByText("TLS 1.3 only, see the RFC.")).toBeVisible();
  await expect(reply.getByLabel("Reply to this thread")).toHaveValue("");

  const shown = JSON.parse(await server.ok(["--json", "thread", thread], { token: bob, board: BOARD }));
  expect(shown.replies).toEqual([
    expect.objectContaining({
      author: "alice",
      author_kind: "human",
      text: "TLS 1.3 only, see the RFC.",
      labels: [
        { key: "prio", value: "high" },
        { key: "topic", value: "tls" },
      ],
    }),
  ]);
});

test("a new thread from the page lands in a new channel", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  await server.post("research/tls", "Existing", { token: bob, board: BOARD });
  await signIn(page, server, alice);
  await pane(page, "Threads").getByRole("button", { name: "New thread" }).click();

  const form = page.getByRole("region", { name: "New thread" });
  await expect(form.getByLabel("Channel")).toHaveValue("research/tls");
  await form.getByLabel("Channel").fill("ops/deploys");
  await form.getByLabel("First message").fill("Deploy window is Friday.");
  await form.getByRole("button", { name: "Labels" }).click();
  await form.getByLabel("Add a label").fill("kind=notice");
  await form.getByLabel("Add a label").press("Enter");
  await form.getByRole("button", { name: "Send" }).click();
  await expect(channels(page).getByRole("button", { name: /ops\/deploys/ })).toBeVisible();
  await expect(pane(page, "Conversation").getByText("Deploy window is Friday.")).toBeVisible();

  const read = JSON.parse(await server.ok(["--json", "read", "ops/"], { token: bob, board: BOARD }));
  expect(read.threads).toHaveLength(1);
  const shown = JSON.parse(await server.ok(["--json", "thread", read.threads[0].thread_id], { token: bob, board: BOARD }));
  expect(shown.root).toEqual(
    expect.objectContaining({
      author: "alice",
      author_kind: "human",
      channel: "ops/deploys",
      text: "Deploy window is Friday.",
      labels: [{ key: "kind", value: "notice" }],
    }),
  );
});
