// Onboarding: "You have access as …" survives a reload without inspecting every repository on GitHub.
//
// The member name of a confirmed access is kept for the browser tab (sessionStorage), and only shown
// back to the same signed-in user, in the same workspace, for a few minutes. Signing out clears it.
// It is a display hint: clicking the row always re-checks on the server.

/** How long a remembered access is shown as confirmed. */
export const ACCESS_MEMORY_TTL_MS = 5 * 60 * 1000;
const PREFIX = "gitfacet:access:";

type Scope = { userId: string; workspaceId: string; repoId: string };
type Entry = { name: string; at: number };

/** The subset of `Storage` used here (tests pass a Map-backed one). */
export type AccessStorage = Pick<Storage, "getItem" | "setItem" | "removeItem" | "key" | "length">;

const keyOf = (s: Scope) => `${PREFIX}${s.userId}:${s.workspaceId}:${s.repoId}`;

function tabStorage(): AccessStorage | null {
  try {
    return window.sessionStorage;
  } catch {
    return null;
  }
}

/** Member name this user had access as, if confirmed less than `ACCESS_MEMORY_TTL_MS` ago. */
export function recallAccess(scope: Scope, storage = tabStorage(), now = Date.now()): string | null {
  if (!storage || !scope.userId) return null;
  try {
    const raw = storage.getItem(keyOf(scope));
    if (!raw) return null;
    const e = JSON.parse(raw) as Partial<Entry>;
    if (typeof e.name !== "string" || typeof e.at !== "number" || now - e.at > ACCESS_MEMORY_TTL_MS || e.at > now) {
      storage.removeItem(keyOf(scope));
      return null;
    }
    return e.name;
  } catch {
    return null;
  }
}

/** Records the result of a check: a member name when ready, `null` to forget. */
export function rememberAccess(scope: Scope, memberName: string | null, storage = tabStorage(), now = Date.now()): void {
  if (!storage || !scope.userId) return;
  try {
    if (memberName) storage.setItem(keyOf(scope), JSON.stringify({ name: memberName, at: now } satisfies Entry));
    else storage.removeItem(keyOf(scope));
  } catch {}
}

/** Forgets every remembered access in this tab: called on sign-out. */
export function clearAccessMemory(storage = tabStorage()): void {
  if (!storage) return;
  try {
    const keys: string[] = [];
    for (let i = 0; i < storage.length; i++) {
      const k = storage.key(i);
      if (k?.startsWith(PREFIX)) keys.push(k);
    }
    for (const k of keys) storage.removeItem(k);
  } catch {}
}
