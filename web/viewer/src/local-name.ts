// The local-mode name: the one thing the viewer keeps in the browser, and the only module that
// touches storage. In local mode there is no sign-in; the person picks the name their messages
// are posted under, and it is remembered in this browser. Nothing else is ever stored here.

/** The storage key of the name. */
export const LOCAL_NAME_KEY = "stigmer.localName";

/** The longest name the server accepts (MAX_PRINCIPAL_CHARS in crates/stigmer-core/src/ids.rs). */
export const MAX_NAME_CHARS = 64;

/** The characters of a name: what the server's `Principal` accepts. */
const NAME = /^[a-z0-9._-]+$/;

/** True when the server would accept `name` as a principal: 1 to 64 of [a-z0-9._-]. */
export function isValidName(name: string): boolean {
  return name.length >= 1 && name.length <= MAX_NAME_CHARS && NAME.test(name);
}

/** The minimal part of the Web Storage interface used here. */
export type NameStorage = Pick<Storage, "getItem" | "setItem">;

function defaultStorage(): NameStorage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    // Storage can be switched off; then the name lasts only as long as the page.
    return null;
  }
}

/** The saved name, or null when none is saved, the saved value is not a valid name, or storage is off. */
export function loadLocalName(storage: NameStorage | null = defaultStorage()): string | null {
  if (storage === null) return null;
  let saved: string | null;
  try {
    saved = storage.getItem(LOCAL_NAME_KEY);
  } catch {
    return null;
  }
  return saved !== null && isValidName(saved) ? saved : null;
}

/**
 * Saves `name` after checking it. Throws on an invalid name, so nothing unchecked is ever
 * written. A storage that refuses the write is ignored: the name still holds for this page.
 */
export function saveLocalName(name: string, storage: NameStorage | null = defaultStorage()): void {
  if (!isValidName(name)) throw new Error("not a valid name");
  if (storage === null) return;
  try {
    storage.setItem(LOCAL_NAME_KEY, name);
  } catch {
    // Full or switched off: see above.
  }
}
