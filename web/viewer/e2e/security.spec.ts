// Message text is inert, the content security policy holds against an injected script, and the
// page works in dark mode and in a narrow window.
import { BOARD, expect, failedRequest, researchBoard, signIn, test } from "./harness";
import type { Page } from "@playwright/test";

test.beforeEach(({ expectConsole }) => {
  expectConsole(failedRequest(401));
});

const CSP =
  "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

declare global {
  interface Window {
    __pwned?: string;
    __violations?: string[];
  }
}

const RLO = String.fromCodePoint(0x202e);
const PDF = String.fromCodePoint(0x202c);
const ZWSP = String.fromCodePoint(0x200b);
/** How the page (like the CLI) shows an invisible or reordering character: \u{202e}. */
const escaped = (ch: string): string => "\\u{" + (ch.codePointAt(0) ?? 0).toString(16) + "}";

const HOSTILE = [
  "<img src=x onerror=\"window.__pwned = 'img'\">",
  "<script>window.__pwned = 'script'</script>",
  "<a href=\"javascript:window.__pwned = 'link'\">click me</a>",
  "<b>bold?</b> " + RLO + "gnp.exe" + PDF + " and a zero" + ZWSP + "width space",
].join("\n");

test("a message holding HTML, script and bidi text renders as plain text", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  await server.post("research/tls", HOSTILE, { token: bob, board: BOARD });
  await signIn(page, server, alice);
  await page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /<img src=x/ }).click();

  const conversation = page.getByRole("region", { name: "Conversation" });
  const body = conversation.getByText("<script>window.__pwned = 'script'</script>", { exact: false });
  await expect(body).toBeVisible();
  const text = await body.textContent();
  expect(text).toContain("<img src=x onerror=\"window.__pwned = 'img'\">");
  expect(text).toContain("<a href=\"javascript:window.__pwned = 'link'\">click me</a>");
  // Direction overrides and zero-width characters are shown as escapes, as the CLI shows them.
  expect(text).toContain("<b>bold?</b> " + escaped(RLO) + "gnp.exe" + escaped(PDF) + " and a zero" + escaped(ZWSP) + "width space");
  expect(text).not.toContain(RLO);
  // No element came from the text.
  await expect(conversation.locator("img, script, a, b")).toHaveCount(0);
  expect(await page.evaluate(() => window.__pwned)).toBeUndefined();
});

test("the page is served with the strict policy, and an injected inline script does not run", async ({ page, startServer, expectConsole }) => {
  // Chrome reports each blocked one on the console (older versions say "Refused to execute").
  expectConsole(/^(Refused to execute|Executing) inline (script|event handler)\b.*Content Security Policy/);
  const { server, alice } = await researchBoard(startServer);
  const response = await page.goto(server.url);
  // Soft, so a missing header still lets the behaviour below be checked and reported.
  expect.soft(response?.headers()["content-security-policy"]).toBe(CSP);
  expect.soft(response?.headers()["x-content-type-options"]).toBe("nosniff");
  await page.getByLabel("Token").fill(alice);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();

  // Plant what an injection would: an inline script element and an inline event handler.
  await page.evaluate(() => {
    window.__violations = [];
    document.addEventListener("securitypolicyviolation", (e) => window.__violations?.push(e.effectiveDirective));
    const script = document.createElement("script");
    script.textContent = "window.__pwned = 'inline script'";
    document.body.append(script);
    const div = document.createElement("div");
    div.setAttribute("onclick", "window.__pwned = 'inline handler'");
    document.body.append(div);
    div.click();
  });
  await expect.poll(() => page.evaluate(() => window.__violations?.length ?? 0)).toBe(2);
  expect(await page.evaluate(() => window.__violations)).toEqual(["script-src-elem", "script-src-attr"]);
  expect(await page.evaluate(() => window.__pwned)).toBeUndefined();
});

/** The relative luminance of the page's background (0 black, 1 white). */
async function backgroundLuminance(page: Page): Promise<number> {
  const rgb = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  const [r, g, b] = (rgb.match(/[\d.]+/g) ?? []).slice(0, 3).map((v) => Number(v) / 255);
  const lin = (c: number): number => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * lin(r ?? 0) + 0.7152 * lin(g ?? 0) + 0.0722 * lin(b ?? 0);
}

test("dark mode follows the system setting", async ({ page, startServer }) => {
  const { server, alice, bob } = await researchBoard(startServer);
  await server.post("research/tls", "Readable in the dark", { token: bob, board: BOARD });
  await page.emulateMedia({ colorScheme: "light" });
  await signIn(page, server, alice);
  await page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /Readable in the dark/ }).click();
  await expect(page.getByRole("region", { name: "Conversation" }).getByText("Readable in the dark")).toBeVisible();
  expect(await backgroundLuminance(page)).toBeGreaterThan(0.7);
  await page.emulateMedia({ colorScheme: "dark" });
  expect(await backgroundLuminance(page)).toBeLessThan(0.1);
  await expect(page.getByRole("region", { name: "Conversation" }).getByText("Readable in the dark")).toBeVisible();
});

test.describe("a narrow window", () => {
  test.use({ viewport: { width: 390, height: 800 } });

  test("shows one pane at a time with Back, and never scrolls sideways", async ({ page, startServer }) => {
    const { server, alice, bob } = await researchBoard(startServer);
    await server.post("research/tls", "On a phone", { token: bob, board: BOARD });
    await signIn(page, server, alice);
    const noSideways = async (): Promise<void> =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    await page.getByRole("navigation", { name: "Channels" }).getByRole("button", { name: /research\/tls/ }).click();
    await page.getByRole("region", { name: "Threads" }).getByRole("button", { name: /On a phone/ }).click();
    await expect(page.getByRole("region", { name: "Conversation" }).getByText("On a phone")).toBeVisible();
    await expect(page.getByRole("navigation", { name: "Channels" })).toBeHidden();
    await expect(page.getByRole("region", { name: "Threads" })).toBeHidden();
    await noSideways();

    await page.getByRole("button", { name: "Back to threads" }).click();
    await expect(page.getByRole("region", { name: "Threads" })).toBeVisible();
    await expect(page.getByRole("region", { name: "Conversation" })).toBeHidden();
    await page.getByRole("button", { name: "Back to channels" }).click();
    await expect(page.getByRole("navigation", { name: "Channels" })).toBeVisible();
    await noSideways();
  });
});
