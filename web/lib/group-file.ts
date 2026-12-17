// Editing a group file (`.org/groups/<name>.yaml`) the way the gateway accepts it: only `version` and
// `members` (server/crates/acl, `validate_group`). Shared by the group editor and identity removal.
import { isScalar, type YAMLMap } from "yaml";

/** Has no effect, and the gateway refuses it on push: only repository admins change `.org/`. */
export const DROPPED_GROUP_KEY = "owners";

/**
 * Removes `owners` from a group file's map. A comment above it stays, on the key that follows.
 * Returns whether it was there.
 */
export function dropOwners(root: YAMLMap): boolean {
  const items = root.items;
  const at = items.findIndex((p) => isScalar(p.key) && p.key.value === DROPPED_GROUP_KEY);
  if (at < 0) return false;
  const key = items[at].key;
  const note = isScalar(key) ? key.commentBefore : undefined;
  items.splice(at, 1);
  const next = items[at]?.key;
  if (note && isScalar(next)) next.commentBefore = [note, next.commentBefore].filter(Boolean).join("\n");
  return true;
}
