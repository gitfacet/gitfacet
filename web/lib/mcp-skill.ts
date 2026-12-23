// What the connector lists about a skill: a `SKILL.md` file whose front matter says what it is for.
import { isMap, parseDocument } from "yaml";
import { baseName } from "./acl.ts";

const MAX_NAME = 100;
const MAX_DESCRIPTION = 1024;
const MAX_HEADER = 16 * 1024;

export type SkillHeader = { name: string | null; description: string | null };

export const isSkillFile = (path: string) => baseName(path).toLowerCase() === "skill.md";

/** Name used when the front matter gives none: the skill's folder, or the repository at the root. */
export const skillFolderName = (repo: string, path: string) => path.split("/").at(-2) ?? repo.split("/").at(-1)!;

/** Name and description from the front matter. A missing, malformed or oversized header gives nulls: it must not fail the whole listing. */
export function skillHeader(text: string): SkillHeader {
  const none = { name: null, description: null };
  const block = /^\uFEFF?---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(text)?.[1];
  if (block === undefined || block.length > MAX_HEADER) return none;
  try {
    const doc = parseDocument(block);
    if (doc.errors.length || !isMap(doc.contents)) return none;
    const field = (key: string, max: number) => {
      // Plain strings only: aliases are not followed.
      const value = doc.get(key);
      return typeof value === "string" && value.trim() ? value.trim().slice(0, max) : null;
    };
    return { name: field("name", MAX_NAME), description: field("description", MAX_DESCRIPTION) };
  } catch {
    return none;
  }
}

/** Headers by blob, so repeated listings don't read skills again. Filled only for files the caller can read. */
export class SkillHeaderCache {
  private readonly map = new Map<string, SkillHeader>();
  private readonly max: number;
  constructor(max = 2000) {
    this.max = max;
  }
  async get(key: string, load: () => Promise<string>): Promise<SkillHeader> {
    const hit = this.map.get(key);
    const value = hit ?? skillHeader(await load());
    this.map.delete(key);
    this.map.set(key, value);
    if (this.map.size > this.max) this.map.delete(this.map.keys().next().value as string);
    return value;
  }
}
