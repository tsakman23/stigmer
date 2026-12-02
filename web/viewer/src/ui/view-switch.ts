// The switch between a board's conversation and its Manage view: two toggle buttons
// (aria-pressed), one view at a time. Shown to a board admin in network mode and in local mode.

import { h, setAttr } from "../dom";
import { MESSAGES } from "../messages";
import { button } from "./parts";

export type View = "conversation" | "manage";

export type ViewSwitch = { root: HTMLElement; show(view: View): void };

/** `onChange` gets the view chosen; `show` only marks which view is shown. */
export function viewSwitch(onChange: (view: View) => void): ViewSwitch {
  const conversation = button(MESSAGES.viewConversation, () => onChange("conversation"), "plain");
  const manage = button(MESSAGES.viewManage, () => onChange("manage"), "plain");
  const show = (view: View): void => {
    setAttr(conversation, "aria-pressed", view === "conversation" ? "true" : "false");
    setAttr(manage, "aria-pressed", view === "manage" ? "true" : "false");
  };
  show("conversation");
  const root = h("nav", { class: "view-switch", "aria-label": MESSAGES.viewSwitchLabel }, conversation, manage);
  return { root, show };
}
