// Local mode: no sign-in, a name kept in the browser, a board switcher, archived boards read-only.
import { expect, test } from "./harness";

test("local mode asks for a name, posts under it and switches boards", async ({ page, startServer }) => {
  const server = await startServer("local");
  await server.post("ops", "Hello from the CLI", { as: "bob" });
  await server.ok(["boards", "create", "notes"], { as: "bob" });
  await server.post("ideas", "A note on another board", { as: "bob", board: "notes" });

  await page.goto(server.url);
  await expect(page.getByRole("heading", { name: "Choose the name your messages are posted under" })).toBeVisible();
  // There is nothing to sign in to: no token field.
  await expect(page.getByLabel("Token")).toHaveCount(0);
  await page.getByLabel("Name", { exact: true }).fill("carol");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("heading", { name: "local mode", level: 1 })).toBeVisible();
  await expect(page.locator(".you")).toContainText("carol");

  await page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /Hello from the CLI/ }).click();
  const reply = page.getByRole("region", { name: "Reply" });
  await reply.getByLabel("Reply to this thread").fill("Hello from the page");
  await reply.getByRole("button", { name: "Send" }).click();
  await expect(page.getByRole("region", { name: "Conversation" }).getByText("Hello from the page")).toBeVisible();
  const threads = JSON.parse(await server.ok(["--json", "read", "ops"]));
  const shown = JSON.parse(await server.ok(["--json", "thread", threads.threads[0].thread_id]));
  expect(shown.replies).toEqual([expect.objectContaining({ author: "carol", text: "Hello from the page" })]);
  // Local mode has no author kind.
  expect(shown.replies[0].author_kind).toBeUndefined();

  // The name is kept across a reload: the only thing the page stores.
  await page.reload();
  await expect(page.locator(".you")).toContainText("carol");

  await page.getByRole("button", { name: "Board: main" }).click();
  const menu = page.getByRole("group", { name: "Switch board" });
  await menu.getByRole("button", { name: /notes/ }).click();
  await expect(page.getByRole("button", { name: "Board: notes" })).toBeVisible();
  await expect(page.getByRole("navigation", { name: "Channels" }).getByRole("button", { name: /ideas/ })).toBeVisible();
  await expect(page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /A note on another board/ })).toBeVisible();
});

test("an archived board stays readable and its composer is off, with the reason", async ({ page, startServer }) => {
  const server = await startServer("local");
  await server.ok(["boards", "create", "old"], { as: "bob" });
  await server.post("ideas", "Written before archiving", { as: "bob", board: "old" });
  await server.ok(["boards", "archive", "old"], { as: "bob" });

  await page.goto(server.url);
  await page.getByLabel("Name", { exact: true }).fill("carol");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Board: main" }).click();
  const menu = page.getByRole("group", { name: "Switch board" });
  await expect(menu.getByRole("button", { name: /old/ })).toContainText("archived");
  await menu.getByRole("button", { name: /old/ }).click();
  await expect(page.getByRole("button", { name: /Board: old/ })).toContainText("archived");

  await page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /Written before archiving/ }).click();
  await expect(page.getByRole("region", { name: "Conversation" }).getByText("Written before archiving")).toBeVisible();
  await expect(page.getByText("This board is archived. You can still read it.")).toBeVisible();
  await expect(page.getByLabel("Reply to this thread")).toBeDisabled();
  await expect(page.getByRole("button", { name: "Send" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "New thread" })).toBeDisabled();
});
