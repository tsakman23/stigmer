// The Tokens list of the Manage view: whose each token is, their role, the token's id (not a
// secret: the command-line tool prints it too), its state, expiry and last use, and Revoke for an
// active one. The server sends no secret, so none can be shown. It sends no way to tell which
// token this page signed in with either: the person's own tokens are marked "you", and after one
// is revoked the page asks the server whether its session still holds.

import { h } from "../dom";
import type { TokenInfo } from "../api";
import { manageFailure, tokenState, type TokenState } from "../manage";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { timeLabel } from "./format";
import { listSection, tags, type Ask, type ListSection, type ManageContext } from "./manage-list";
import { button } from "./parts";

const STATE_WORDS: Record<TokenState, string> = {
  active: MESSAGES.tokenActive,
  revoked: MESSAGES.tokenRevoked,
  expired: MESSAGES.tokenExpired,
};

export function tokensSection(ctx: ManageContext): ListSection {
  const api = ctx.store.api;
  let section: ListSection | null = null;
  const row = (token: TokenInfo, ask: Ask): HTMLElement => {
    const mine = token.principal === ctx.me;
    const state = tokenState(token, ctx.now());
    const facts = h(
      "div",
      { class: "manage-facts" },
      h("span", { class: "manage-name" }, displayText(token.principal)),
      ...tags(token.role, null, mine),
      h("span", { class: "tag token-state", "data-state": state }, STATE_WORDS[state]),
      h("span", { class: "manage-meta" }, MESSAGES.tokenId, h("code", null, displayText(token.id))),
      h("span", { class: "manage-meta" }, MESSAGES.tokenExpires, timeLabel(token.expires_at_ms)),
      h("span", { class: "manage-meta" }, ...(token.last_seen_ms === null ? [MESSAGES.neverUsed] : [MESSAGES.lastUsed, timeLabel(token.last_seen_ms)])),
    );
    const li = h("li", { class: "manage-row" }, facts);
    let signedOut = false;
    if (state !== "active") return li;
    const slot = h("div", { class: "confirm-slot" });
    const start = button(
      MESSAGES.revokeToken,
      () =>
        ask(start, slot, {
          title: MESSAGES.revokeTitle(token.principal, token.id),
          effect: mine ? MESSAGES.revokeOwnEffect : MESSAGES.revokeEffect,
          action: MESSAGES.revokeTokenConfirm,
          working: MESSAGES.revoking,
          failure: (err) => manageFailure(err, MESSAGES.actionFailed, MESSAGES.tokenGone),
          run: async () => {
            await api.revokeToken(ctx.board, token.id);
            ctx.status.textContent = MESSAGES.tokenRevokedDone(token.id);
            // Signed out if it was this page's own token; the lists go with the page then.
            signedOut = mine && (await ctx.store.ownTokenRevoked());
          },
          done: () => {
            if (signedOut) return;
            section?.focus();
            void section?.reload();
          },
        }),
      "plain",
    );
    li.append(h("div", { class: "manage-actions" }, start), slot);
    return li;
  };
  section = listSection({
    id: "tokens",
    title: MESSAGES.tokensTitle,
    note: MESSAGES.tokensNote,
    loadingText: MESSAGES.tokensLoading,
    failedText: MESSAGES.tokensFailed,
    emptyText: MESSAGES.tokensEmpty,
    load: () => api.tokens(ctx.board),
    row,
    confirmations: ctx.confirmations,
  });
  return section;
}
