// Invite someone: a form (who it is for, the role, how long it lasts, within the server's limits)
// and, once the server has made the invite, its secret shown once in a read-only box with Copy.
// The secret lives only in that box's value: never in text, an attribute, the title, a label, the
// status line, storage or a URL. It is cleared, and the box dropped, on Done, on creating another,
// and when the view goes (leaving Manage, signing out, the session ending). The server keeps no
// list of invites and cannot withdraw one, and the section says so.

import { h } from "../dom";
import type { PrincipalKind, Role } from "../api";
import { INVITE_DEFAULT_MINUTES, INVITE_KINDS, INVITE_MAX_MINUTES, manageFailure, parseMinutes, rolesFor } from "../manage";
import { MESSAGES } from "../messages";
import { timeLabel } from "./format";
import type { ManageContext } from "./manage-list";
import { alertLine, busy, button, field, input } from "./parts";

const KIND_WORDS: Record<PrincipalKind, string> = {
  human: MESSAGES.kindHuman,
  agent: MESSAGES.kindAgent,
  bridge: MESSAGES.kindBridge,
};

/** An empty select with id `id`, tied to its hint when `hint`; `fill` gives it its options. */
function select(id: string, hint: boolean): HTMLSelectElement {
  const props: Record<string, string> = { id, name: id };
  if (hint) props["aria-describedby"] = `${id}-hint`;
  return h("select", props) as HTMLSelectElement;
}

/** Replaces the options of `control` with `choices` as [value, words], and chooses the first. */
function fill(control: HTMLSelectElement, choices: readonly (readonly [string, string])[]): void {
  control.replaceChildren(...choices.map(([value, words]) => h("option", { value }, words)));
  control.value = choices[0]?.[0] ?? "";
}

/** A label, `control` and a hint under it, tied together. */
function row(label: string, control: HTMLElement, hint: string): HTMLElement {
  return h("div", { class: "field" }, h("label", { for: control.id }, label), control, h("p", { id: `${control.id}-hint`, class: "hint" }, hint));
}

export type InvitesSection = { root: HTMLElement; dispose(): void };

export function invitesSection(ctx: ManageContext): InvitesSection {
  let gone = false;
  const kind = select("invite-kind", true);
  const role = select("invite-role", true);
  fill(kind, INVITE_KINDS.map((k) => [k, KIND_WORDS[k]] as const));
  const roles = (): void => fill(role, rolesFor(kind.value as PrincipalKind).map((r) => [r, r] as const));
  roles();
  kind.addEventListener("change", roles);
  const minutes = h("input", {
    id: "invite-minutes",
    name: "invite-minutes",
    type: "number",
    min: "1",
    max: String(INVITE_MAX_MINUTES),
    autocomplete: "off",
    "aria-describedby": "invite-minutes-hint",
  }) as HTMLInputElement;
  minutes.value = String(INVITE_DEFAULT_MINUTES);
  const error = alertLine();
  const result = h("div", { class: "invite-result" });
  /** The box that holds the secret while it is shown; null when none is. */
  let box: HTMLInputElement | null = null;

  /** Takes the secret off the page: out of the box, and the box out of the section. */
  const clear = (): void => {
    if (box !== null) box.value = "";
    box = null;
    result.replaceChildren();
  };

  const create = button(MESSAGES.createInvite, () => void busy([create], submit));

  const show = (secret: string, expiresAtMs: number, forKind: PrincipalKind, forRole: Role): void => {
    const shown = input("new-invite", "text", { readOnly: true });
    shown.value = secret;
    box = shown;
    const copied = h("span", { class: "copied", role: "status" });
    const copyError = alertLine();
    const copy = button(
      MESSAGES.copy,
      () => {
        const current = box;
        if (current === null) return;
        copyError.textContent = "";
        void ctx.copy(current.value).then(
          () => {
            copied.textContent = MESSAGES.copied;
          },
          () => {
            copied.textContent = "";
            current.focus();
            current.select();
            copyError.textContent = MESSAGES.inviteCopyFailed;
          },
        );
      },
      "plain",
    );
    const done = button(MESSAGES.inviteDone, () => {
      clear();
      ctx.status.textContent = "";
      create.focus();
    });
    result.replaceChildren(
      h("p", { class: "warning" }, MESSAGES.inviteOnce),
      field(MESSAGES.inviteSecretLabel, shown),
      copyError,
      h("div", { class: "actions" }, copy, copied, done),
      h("p", { class: "hint" }, MESSAGES.inviteFor(KIND_WORDS[forKind], forRole), timeLabel(expiresAtMs), "."),
      h("p", { class: "hint" }, MESSAGES.inviteHowToJoin),
    );
    shown.focus();
  };

  const submit = async (): Promise<void> => {
    clear();
    error.textContent = "";
    const asked = parseMinutes(minutes.value);
    if (asked === null) {
      error.textContent = MESSAGES.inviteMinutesInvalid(INVITE_MAX_MINUTES);
      minutes.focus();
      return;
    }
    const forKind = kind.value as PrincipalKind;
    const forRole = role.value as Role;
    create.textContent = MESSAGES.creatingInvite;
    try {
      const made = await ctx.store.api.createInvite(ctx.board, { kind: forKind, role: forRole, expires_in_minutes: asked });
      // The view went while the request was out: the secret is never put on the page.
      if (gone) return;
      ctx.status.textContent = MESSAGES.inviteCreated;
      show(made.invite, made.expires_at_ms, forKind, forRole);
    } catch (err) {
      if (!gone) error.textContent = manageFailure(err, MESSAGES.inviteFailed);
    } finally {
      create.textContent = MESSAGES.createInvite;
    }
  };

  const root = h(
    "section",
    { class: "manage-section", "aria-labelledby": "invites-title" },
    h("h2", { id: "invites-title", class: "section-title" }, MESSAGES.invitesTitle),
    h("p", { class: "hint" }, MESSAGES.invitesNote),
    h(
      "div",
      { class: "invite-form" },
      row(MESSAGES.inviteKindLabel, kind, MESSAGES.inviteKindHint),
      row(MESSAGES.inviteRoleLabel, role, MESSAGES.inviteRoleHint),
      row(MESSAGES.inviteMinutesLabel, minutes, MESSAGES.inviteMinutesHint(INVITE_MAX_MINUTES, INVITE_DEFAULT_MINUTES)),
    ),
    error,
    h("div", { class: "actions" }, create),
    result,
  );
  return {
    root,
    dispose: () => {
      gone = true;
      clear();
    },
  };
}
