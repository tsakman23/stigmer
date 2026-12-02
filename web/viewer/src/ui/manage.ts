// The Manage view of a board admin's board (network mode): its members, an invite form and its
// tokens, one under the other, with Refresh. Shown instead of the conversation, never beside it;
// the shell builds it on entering and disposes of it on leaving, which takes any invite secret off
// the page. Local mode has no members, invites or tokens: its Manage view is a note saying how to
// switch the server to network mode, and calls nothing.

import { h } from "../dom";
import { MESSAGES } from "../messages";
import { invitesSection } from "./invites";
import { Confirmations, type ManageContext } from "./manage-list";
import { membersSection } from "./members";
import { button } from "./parts";
import { tokensSection } from "./tokens";

export type ManageView = { root: HTMLElement; focus: HTMLElement; dispose(): void };

const TITLE_ID = "manage-title";

function frame(title: HTMLElement, ...children: Node[]): HTMLElement {
  return h("section", { class: "manage-screen", "aria-labelledby": TITLE_ID }, title, ...children);
}

/** `ctx` without the view's own confirmations, which the view makes. */
export function manageView(given: Omit<ManageContext, "confirmations">): ManageView {
  const ctx: ManageContext = { ...given, confirmations: new Confirmations() };
  const title = h("h2", { id: TITLE_ID, class: "screen-title", tabindex: "-1" }, MESSAGES.manageTitle(ctx.board));
  const tokens = tokensSection(ctx);
  // Removing a member revokes their tokens: both lists are read again.
  const members = membersSection(ctx, () => {
    void members.reload();
    void tokens.reload();
  });
  const invites = invitesSection(ctx);
  const refresh = button(
    MESSAGES.refresh,
    () => {
      void members.reload();
      void tokens.reload();
    },
    "plain",
  );
  // A reload redraws the rows: it waits until no confirmation is open.
  ctx.confirmations.subscribe(() => {
    refresh.disabled = ctx.confirmations.isOpen;
  });
  const head = h("div", { class: "manage-head" }, title, refresh);
  return {
    root: frame(head, members.root, invites.root, tokens.root),
    focus: title,
    dispose: () => {
      ctx.confirmations.closeAll();
      members.dispose();
      invites.dispose();
      tokens.dispose();
    },
  };
}

/** Local mode's Manage view: the note, and no request. */
export function localManageView(): ManageView {
  const title = h("h2", { id: TITLE_ID, class: "screen-title", tabindex: "-1" }, MESSAGES.viewManage);
  return { root: frame(title, h("p", { class: "lede manage-note" }, MESSAGES.manageLocalNote)), focus: title, dispose: () => {} };
}
