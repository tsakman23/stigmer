// The Members list of the Manage view: each member's name, whether it is you, their role and
// kind, when any of their tokens was last used, and Remove with a confirmation that says what
// the server does (every token of theirs on the board is revoked in the same step). Removing
// yourself is allowed by the server; it revokes this page's own token, so the page signs out.

import { h } from "../dom";
import type { MemberInfo } from "../api";
import { manageFailure } from "../manage";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { timeLabel } from "./format";
import { listSection, tags, type Ask, type ListSection, type ManageContext } from "./manage-list";
import { button } from "./parts";

/** "last seen <time>" or "not seen yet". */
const seen = (atMs: number | null): HTMLElement =>
  h("span", { class: "manage-meta" }, ...(atMs === null ? [MESSAGES.neverSeen] : [MESSAGES.lastSeen, timeLabel(atMs)]));

/** `onRemoved` follows the removal of someone else (the lists are read again). */
export function membersSection(ctx: ManageContext, onRemoved: () => void): ListSection {
  const api = ctx.store.api;
  const row = (member: MemberInfo, ask: Ask): HTMLElement => {
    const mine = member.name === ctx.me;
    const slot = h("div", { class: "confirm-slot" });
    const start = button(
      MESSAGES.removeMember,
      () =>
        ask(start, slot, {
          title: mine ? MESSAGES.removeSelfTitle : MESSAGES.removeTitle(member.name),
          effect: mine ? MESSAGES.removeSelfEffect : MESSAGES.removeEffect,
          action: MESSAGES.removeMemberConfirm,
          working: MESSAGES.removing,
          failure: (err) => manageFailure(err, MESSAGES.actionFailed, MESSAGES.memberGone),
          run: async () => {
            await api.removeMember(ctx.board, member.name);
            if (mine) ctx.store.removedSelf(ctx.board);
            else ctx.status.textContent = MESSAGES.memberRemoved(member.name);
          },
          // After the panel has closed: the lists are read again (the page has gone if it was you).
          done: () => {
            if (mine) return;
            section.focus();
            onRemoved();
          },
        }),
      "plain",
    );
    return h(
      "li",
      { class: "manage-row" },
      h("div", { class: "manage-facts" }, h("span", { class: "manage-name" }, displayText(member.name)), ...tags(member.role, member.kind, mine), seen(member.last_seen_ms)),
      h("div", { class: "manage-actions" }, start),
      slot,
    );
  };
  const section = listSection({
    id: "members",
    title: MESSAGES.membersTitle,
    loadingText: MESSAGES.membersLoading,
    failedText: MESSAGES.membersFailed,
    emptyText: MESSAGES.membersEmpty,
    extra: (members) => (members.length === 1 && members[0]?.name === ctx.me ? MESSAGES.membersOnlyYou : null),
    load: () => api.members(ctx.board),
    row,
    confirmations: ctx.confirmations,
  });
  return section;
}
