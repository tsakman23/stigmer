// Creating a board: the name rules checked before sending, and the server's refusals in plain words.

import { afterEach, describe, expect, it, vi } from "vitest";

import { BOARD_NAME_MAX, boardNameProblem } from "../src/boards";
import { MESSAGES } from "../src/messages";
import { BOARDS_URL, CREATE_URL, board, instanceRoutes, refusal, requests, rows } from "./boards-helpers";
import { harness } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("board name rules", () => {
  it.each([
    ["team", null],
    ["a", null],
    ["a.b_c-9", null],
    ["x".repeat(BOARD_NAME_MAX), null],
    [".hidden", null],
    ["x".repeat(BOARD_NAME_MAX + 1), MESSAGES.boardNameTooLong],
    ["Team", MESSAGES.boardNameChars],
    [".", MESSAGES.boardNameDots],
    ["..", MESSAGES.boardNameDots],
    ["...", MESSAGES.boardNameDots],
    ["", MESSAGES.boardNameEmpty],
    ["a/b", MESSAGES.boardNameChars],
    ["a b", MESSAGES.boardNameChars],
    ["caf\u{e9}", MESSAGES.boardNameChars],
  ])("%j: %s", (name, problem) => {
    expect(boardNameProblem(name)).toBe(problem);
  });
});

async function screen() {
  const h = harness(instanceRoutes());
  await h.load();
  return h;
}

describe("the create form", () => {
  it("ties its label, hint and error to the field", async () => {
    const h = await screen();
    const field = h.root.byId("board-name");
    const label = h.root.descendants().find((e) => e.tagName === "label" && e.getAttribute("for") === "board-name");
    expect(label?.textContent).toBe(MESSAGES.boardNameLabel);
    expect(field.getAttribute("aria-describedby")).toBe("board-name-hint board-name-error");
    expect(h.root.byId("board-name-hint").textContent).toBe(MESSAGES.boardNameHint);
    expect(h.root.byId("board-name-error").getAttribute("role")).toBe("alert");
  });

  it("refuses an invalid name before sending, by the button and by Enter, keeping what was typed", async () => {
    const h = await screen();
    for (const [name, problem] of [
      ["", MESSAGES.boardNameEmpty],
      ["x".repeat(65), MESSAGES.boardNameTooLong],
      ["Team", MESSAGES.boardNameChars],
      ["..", MESSAGES.boardNameDots],
      ["a/b", MESSAGES.boardNameChars],
      // Exactly what was typed: spaces around a name are refused, not trimmed (the server does not trim).
      ["  team", MESSAGES.boardNameChars],
      ["team ", MESSAGES.boardNameChars],
    ] as const) {
      h.type("board-name", name);
      await h.click(MESSAGES.createBoard);
      expect(h.root.byId("board-name-error").textContent, name).toBe(problem);
      expect(h.root.byId("board-name").getAttribute("aria-invalid")).toBe("true");
      expect(h.root.byId("board-name").value).toBe(name);
      expect(h.doc.activeElement).toBe(h.root.byId("board-name"));
      h.root.byId("board-name-error").textContent = "";
      await h.enter("board-name");
      expect(h.root.byId("board-name-error").textContent, name).toBe(problem);
    }
    expect(requests(h).filter((r) => r === CREATE_URL)).toEqual([]);
  });

  it("sends a valid name on Enter", async () => {
    const h = await screen();
    h.routes[CREATE_URL] = { status: 201, body: board("ops") };
    h.type("board-name", "ops");
    await h.enter("board-name");
    expect(requests(h).filter((r) => r === CREATE_URL).length).toBe(1);
  });

  it.each([
    [refusal(409, "conflict", "board already exists"), MESSAGES.boardExists],
    [refusal(403, "forbidden"), MESSAGES.createForbidden],
    [refusal(400, "invalid_input", "invalid body: board id \u{202e}"), "The server refused the name: invalid body: board id \\u{202e}"],
    ["unreachable" as const, MESSAGES.unreachable],
    [refusal(429, "rate_limited"), MESSAGES.slowDown],
    [refusal(500, "internal"), MESSAGES.createFailed],
  ])("says a refusal plainly and keeps the name: %j", async (reply, words) => {
    const h = await screen();
    h.routes[CREATE_URL] = reply;
    h.type("board-name", "team");
    await h.click(MESSAGES.createBoard);
    expect(h.root.byId("board-name-error").textContent).toBe(words);
    expect(h.root.byId("board-name").value).toBe("team");
    expect(rows(h).length).toBe(3);
    // Nothing reloads after a refusal.
    expect(requests(h).filter((r) => r === BOARDS_URL).length).toBe(1);
  });

  it("sends once when clicked twice", async () => {
    const h = await screen();
    h.routes[CREATE_URL] = { status: 201, body: board("ops") };
    h.type("board-name", "ops");
    h.root.button(MESSAGES.createBoard).click();
    h.root.button(MESSAGES.createBoard).click();
    await h.settle();
    expect(requests(h).filter((r) => r === CREATE_URL).length).toBe(1);
  });
});
