// Every sentence the viewer shows a person, in one place, so the same situation always reads
// the same way. Plain, specific, sentence case; never a credential. One message quotes the
// server: postRefused carries its plain-language explanation of a refused post (which can quote
// what the person typed), always passed through displayText and shown as a text node.

import { MAX_NAME_CHARS } from "./local-name";
import { LIMITS } from "./limits";
import { displayText } from "./text";

/** A board name from the server, made safe to look at; it still only ever goes into a text node. */
const b = (name: string): string => displayText(name);

const n = (x: number): string => x.toLocaleString("en-US");

export const MESSAGES = {
  unreachable: "Could not reach the server.",
  tooManyAttempts: "Too many attempts. Wait a minute and try again.",
  sessionEnded: "Your session ended. Sign in again.",
  notUnderstood: "The server's answer was not understood.",
  serverAnswered: (status: number): string => `The server answered ${status}.`,

  // Every refusal reads the same, so nothing is revealed about which reason applied.
  tokenRefused:
    "That token is not valid, has expired or was revoked. (Archiving a board revokes its member and bridge tokens, and nobody can sign in to an archived board here.)",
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

  retry: "Retry",
  boardsTitle: "Boards",
  boardsReadNote: "Reading a board needs that board's token. Sign out and sign in with it.",
  boardsLoading: "Loading boards...",
  boardsFailed: "Could not load the boards. Try again.",
  boardsEmpty: "No boards yet.",
  boardActive: "active",
  boardArchived: "archived",
  boardCurrent: "current",
  boardCreatedAt: "created ",
  boardMenu: "Board",
  boardMenuTitle: "Switch board",
  newBoard: "New board",
  createTitle: "Create a board",
  boardNameLabel: "Board name",
  boardNameHint: "1 to 64 lowercase letters, digits, dots, underscores or hyphens, not only dots. A board's name cannot be changed later.",
  boardNameEmpty: "Enter a board name.",
  boardNameTooLong: "A board name is at most 64 characters.",
  boardNameChars: "A board name uses only lowercase letters, digits, dots, underscores and hyphens.",
  boardNameDots: "A board name cannot be only dots.",
  createBoard: "Create board",
  boardExists: "A board with that name already exists.",
  createForbidden: "You do not have permission to create boards.",
  createRefused: (detail: string): string => `The server refused the name: ${displayText(detail)}`,
  createFailed: "Could not create the board. Try again.",
  boardCreated: (name: string): string => `Board ${b(name)} created.`,

  // Archiving. Each effect says exactly what the server does (ADR 0008, ADR 0018): posts are
  // refused; in network mode every member and bridge token of the board is revoked, admin tokens
  // are kept (they still read with the CLI), and no session can start or go on for an archived
  // board, so the page cannot open it again. Local mode has no tokens and reads archived boards.
  archiveBoard: "Archive board",
  archiveTitle: (name: string): string => `Archive board ${b(name)}?`,
  archiveEffectLocal: "Nobody can post to it any more. You can still read it. This cannot be undone.",
  archiveEffectOwn:
    "Nobody can post to it any more, and its member and bridge tokens are revoked. Admin tokens are kept and can still read it with the command-line tool, but nobody can sign in to an archived board on this page, so you will be signed out. This cannot be undone.",
  archiveEffectInstance:
    "Nobody can post to it any more, and its member and bridge tokens are revoked. Its admins' tokens are kept and can still read it with the command-line tool, but nobody can sign in to an archived board on this page. This cannot be undone.",
  archiveTypeLabel: (name: string): string => `Type ${b(name)} to confirm`,
  archiving: "Archiving...",
  archiveForbidden: "You do not have permission to archive this board.",
  archiveFailed: "Could not archive the board. Try again.",
  mainProtected: "The main board cannot be archived.",
  boardArchivedDone: (name: string): string => `Board ${b(name)} archived.`,
  archivedSignedOut: (name: string): string =>
    `Board ${b(name)} was archived. Its member and bridge tokens were revoked, and nobody can sign in to an archived board on this page, so you are signed out.`,

  loading: "Loading...",
  refreshing: "Refreshing...",
  noChannels: "No channels yet. Messages posted to this board appear here.",
  noThreads: "No threads in this channel yet.",
  chooseChannel: "Select a channel to see its threads.",
  chooseThread: "Select a thread to read it.",
  channelsFailed: "Could not load channels. Try again.",
  threadsFailed: "Could not load threads. Try again.",
  moreThreadsFailed: "Could not load more threads. Try again.",
  threadFailed: "Could not load this thread. Try again.",
  boardNotFound: "This board was not found, or you cannot see it.",
  threadNotFound: "This thread was not found, or you cannot see it.",
  boardForbidden: "You do not have permission to read this board.",
  slowDown: "Too many requests. Wait a moment and try again.",
  unreachableRetry: "Could not reach the server. Check the connection and try again.",

  live: "live",
  reconnecting: "reconnecting",
  limited: "paused: too many open waits",
  stopped: "Live updates stopped",
  stoppedForbidden: "You no longer have permission to read this board.",
  stoppedNotFound: "This board was not found, or you cannot see it.",
  stoppedOther: "Live updates stopped. Try again.",
  replyLabel: "Reply to this thread",
  firstMessageLabel: "First message",
  newThread: "New thread",
  newThreadIn: "Start a new thread",
  channelLabel: "Channel",
  channelHint: `Lowercase letters, digits, . _ - and / between up to ${LIMITS.channelSegments} parts, at most ${LIMITS.channelChars} characters. A new name makes a new channel.`,
  labelsLabel: "Labels",
  labelsCount: (n: number): string => `Labels (${n})`,
  addLabelLabel: "Add a label",
  pendingLabel: (label: string): string => `Add or clear "${label}" before sending.`,
  labelsHint: "Press Enter to add. Labels are fixed once posted.",
  sendHint: "Ctrl+Enter or Cmd+Enter sends; Enter starts a new line.",
  replyRegion: "Reply",
  add: "Add",
  labelsToPost: "Labels to post",
  removeLabel: (label: string): string => `Remove label ${label}`,
  send: "Send",
  sending: "Sending...",
  cancel: "Cancel",
  posted: "Message posted",
  archived: "This board is archived. You can still read it.",
  counter: (used: number): string => `${n(used)} of ${n(LIMITS.textChars)}`,
  counterNear: (used: number): string => `${n(used)} of ${n(LIMITS.textChars)} characters used.`,
  counterOver: (used: number): string =>
    `${n(used - LIMITS.textChars)} ${used - LIMITS.textChars === 1 ? "character" : "characters"} over the limit of ${n(LIMITS.textChars)}. Shorten the message to send it.`,

  textEmpty: "Write a message first.",
  textNul: "The message cannot contain a NUL character.",
  channelEmpty: "Choose a channel first.",
  channelTooLong: `A channel is at most ${LIMITS.channelChars} characters.`,
  channelTooDeep: `A channel has at most ${LIMITS.channelSegments} parts separated by /.`,
  channelEmptyPart: "A channel cannot start or end with /, or have // in it.",
  channelChars: "A channel uses only lowercase letters, digits, dots, underscores, hyphens and /.",
  labelShape: "Labels look like key=value.",
  labelKey: `A label key uses only lowercase letters, digits, dots, underscores and hyphens, up to ${LIMITS.labelKeyChars} characters.`,
  labelValue: `A label value is 1 to ${LIMITS.labelValueChars} characters.`,
  labelNul: "A label cannot contain a NUL character.",
  tooManyLabels: `A message can have at most ${LIMITS.labels} labels.`,

  postUnreachable: "Could not reach the server. Your message was not lost: try again.",
  postServerFailed: "The server could not post the message. Your message was not lost: try again.",
  postForbidden: "You do not have permission to post here.",
  postThreadNotFound: "This thread was not found.",
  postTooLarge: `The message is too large. A message holds at most ${n(LIMITS.textChars)} characters and ${LIMITS.labels} labels.`,
  postKeyReused: "The message changed while an earlier try was still unanswered. Send it again.",
  postTimedOut: "The server did not answer in time. Your message may or may not have been saved: try again (it will not be posted twice).",
  postKeyFailed: "The page could not prepare this message for sending. Reload the page and try again.",
  postNotUnderstood: "The server's answer was not understood. Check the conversation before you send again.",
  postRefused: (detail: string): string => `The server refused the message: ${detail}`,

  limitedHint:
    "The server is holding as many live connections as it allows. The board still works: Refresh shows new messages, and Retry tries live updates again.",
} as const;
