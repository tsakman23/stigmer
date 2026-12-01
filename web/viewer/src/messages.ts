// Every sentence the viewer shows a person, in one place, so the same situation always reads
// the same way. Plain, specific, sentence case; never a credential or a server's own words.

import { MAX_NAME_CHARS } from "./local-name";

export const MESSAGES = {
  unreachable: "Could not reach the server.",
  tooManyAttempts: "Too many attempts. Wait a minute and try again.",
  sessionEnded: "Your session ended. Sign in again.",
  notUnderstood: "The server's answer was not understood.",
  serverAnswered: (status: number): string => `The server answered ${status}.`,

  tokenRefused: "That token is not valid, has expired or was revoked.",
  tokenEmpty: "Paste your token first.",
  signInFailed: "Sign-in did not work. Try again.",
  signOutFailed: "Sign-out did not work. Try again.",

  inviteRefused: "That invite did not work.",
  inviteEmpty: "Paste your invite first.",
  nameTaken: "That name is already taken on this board. Choose another name.",
  joinLocalMode: "This server runs in local mode, where there is nothing to join. Reload the page.",
  tokenSaveNow: "Save this token now. It is shown once.",
  copied: "Copied",
  copyFailed: "Copy did not work. Select the token and copy it yourself.",
  sessionNotStarted: "The session did not start. Keep the token and try again, or sign in with it later.",

  namePrompt: "Choose the name your messages are posted under",
  nameHint: `Lowercase letters, digits, dots, underscores and hyphens, up to ${MAX_NAME_CHARS} characters.`,
  nameInvalid: `Choose a name of lowercase letters, digits, dots, underscores or hyphens, up to ${MAX_NAME_CHARS} characters.`,

  boardPlaceholder: "The board appears here in the next step.",
} as const;
