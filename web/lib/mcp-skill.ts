// What the connector lists about a skill: a `SKILL.md` file whose front matter says what it is for.
import { parseDocument } from "yaml";
import { baseName } from "./acl.ts";

const MAX_NAME = 100;
const MAX_DESCRIPTION = 1024;

export const isSkillFile = (path: string) => baseName(path).toLowerCase() === "skill.md";

/** Name and description from the front matter; the name falls back to the skill's folder, or the repository at the root. */
export function skillSummary(githubRepo: string, path: string, text: string): { name: string; description: string | null } {
  const folder = path.split("/").at(-2) ?? githubRepo.split("/").at(-1)!;
  const block = /^\uFEFF?---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(text)?.[1];
  const doc = block === undefined ? null : parseDocument(block);
  const field = (key: string, max: number) => {
    // A malformed header must not hide the skill, nor fail the whole listing.
    const value = doc && !doc.errors.length && !Array.isArray(doc.contents) && "get" in (doc.contents ?? {}) ? doc.get(key) : undefined;
    return typeof value === "string" && value.trim() ? value.trim().slice(0, max) : null;
  };
  return { name: field("name", MAX_NAME) ?? folder, description: field("description", MAX_DESCRIPTION) };
}
