import { createHash } from "node:crypto";
import { isAlias, isCollection, isScalar, parseDocument, visit } from "yaml";
import type { RepoModel } from "./acl.ts";
import { resolve } from "./acl.ts";

export type CiTrigger = "push:main" | "push:branch" | "pull_request";
export type CiJob = {
  id?: string;
  on: CiTrigger[];
  paths: string[];
  as: string;
  secrets_from?: string;
  run: string[];
  timeout_minutes: number;
};
export type CiWorkflow = { version: 1; jobs: Record<string, CiJob> };
export class CiWorkflowError extends Error { constructor(message: string) { super(message); this.name = "CiWorkflowError"; } }
const MAX_BYTES = 64 * 1024;
const triggers = new Set<CiTrigger>(["push:main", "push:branch", "pull_request"]);
const scalar = (v: unknown): v is string | number | boolean => ["string", "number", "boolean"].includes(typeof v);
function plain(doc: ReturnType<typeof parseDocument>) {
  if (doc.errors.length) throw new CiWorkflowError(`invalid YAML: ${doc.errors[0].message}`);
  let unsafe = false;
  if (doc.contents) {
    visit(doc, (_key, node) => {
      if (isAlias(node) || isCollection(node) && !!node.anchor || isScalar(node) && (node.tag !== undefined || node.value === null)) {
        unsafe = true;
        return visit.BREAK;
      }
      return undefined;
    });
  }
  if (unsafe) throw new CiWorkflowError("YAML anchors, aliases, tags, and null values are not allowed");
  const value = doc.toJS({ mapAsMap: false });
  if (value === null || value === undefined) throw new CiWorkflowError("null values are not allowed");
  return value as unknown;
}
function object(v: unknown, label: string): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v)) throw new CiWorkflowError(`${label} must be a mapping`);
  return v as Record<string, unknown>;
}
function keys(value: Record<string, unknown>, allowed: string[], label: string) {
  for (const k of Object.keys(value)) if (!allowed.includes(k)) throw new CiWorkflowError(`${label}: unknown key "${k}"`);
}
function validFolder(s: string) {
  return !!s && !s.startsWith("/") && !s.endsWith("/") && !s.split("/").some((x) => !x || x === "." || x === "..");
}
function parsePaths(raw: unknown, dir: string): string[] {
  if (raw === undefined) return [];
  if (!Array.isArray(raw) || !raw.length || raw.some((x) => typeof x !== "string")) throw new CiWorkflowError("paths must be a non-empty list of strings");
  return (raw as string[]).map((s) => {
    if (!s || s.startsWith("/") || s.split("/").some((x) => !x || x === "..") || s === "." || s.startsWith("./") || (dir && s !== dir && !s.startsWith(`${dir}/`))) throw new CiWorkflowError(`path glob "${s}" escapes its workflow folder`);
    return s;
  });
}
function parseRun(raw: unknown, id: string): string[] {
  if (typeof raw === "string" && raw.trim()) return raw.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  if (Array.isArray(raw) && raw.length && raw.every((x) => typeof x === "string" && x.trim())) return raw as string[];
  throw new CiWorkflowError(`job "${id}": run must be a non-empty string or list`);
}
export function workflowDir(path: string): string | null {
  if (path === ".gitfacet/ci.yaml") return "";
  const p = path.match(/^(.*)\/.gitfacet\/ci\.yaml$/)?.[1];
  if (!p || p === ".org" || p.startsWith(".org/") || !validFolder(p)) return null;
  return p;
}
export function parseCiWorkflow(path: string, text: string, workflowDirOverride?: string): CiWorkflow {
  if (Buffer.byteLength(text) > MAX_BYTES) throw new CiWorkflowError("workflow exceeds 65536 bytes");
  const dir = workflowDirOverride ?? workflowDir(path);
  if (dir === null) throw new CiWorkflowError("invalid workflow path");
  const doc = parseDocument(text, { version: "1.2", uniqueKeys: true, strict: true, schema: "core", prettyErrors: false });
  if (Object.prototype.hasOwnProperty.call(doc as object, "anchors") && Object.keys((doc as any).anchors || {}).length) throw new CiWorkflowError("YAML anchors, aliases, and tags are not allowed");
  const root = object(plain(doc), "workflow");
  keys(root, ["version", "jobs"], "workflow");
  if (root.version !== 1) throw new CiWorkflowError("version must be integer 1");
  const jobs = object(root.jobs, "jobs");
  if (!Object.keys(jobs).length) throw new CiWorkflowError("jobs must be a non-empty mapping");
  const out: Record<string, CiJob> = {};
  for (const [id, raw] of Object.entries(jobs)) {
    if (!/^[a-z0-9][a-z0-9._-]{0,63}$/.test(id)) throw new CiWorkflowError(`invalid job id "${id}"`);
    const item = object(raw, `job "${id}"`);
    keys(item, ["on", "paths", "as", "secrets_from", "run", "timeout_minutes"], `job "${id}"`);
    const onRaw = typeof item.on === "string" ? [item.on] : item.on;
    if (!Array.isArray(onRaw) || !onRaw.length || onRaw.some((x: unknown) => typeof x !== "string" || !triggers.has(x as CiTrigger))) throw new CiWorkflowError(`job "${id}": invalid trigger`);
    const on = onRaw as CiTrigger[];
    if (new Set(on).size !== on.length) throw new CiWorkflowError(`job "${id}": duplicate trigger`);
    if (typeof item.as !== "string" || !/^agent-[a-z0-9][a-z0-9._-]*$/.test(item.as)) throw new CiWorkflowError(`job "${id}": as must name a service identity`);
    const secrets_from = item.secrets_from === undefined ? undefined : item.secrets_from;
    if (secrets_from !== undefined && (typeof secrets_from !== "string" || !validFolder(secrets_from))) throw new CiWorkflowError(`job "${id}": invalid secrets_from folder`);
    const timeout: number = item.timeout_minutes === undefined ? 15 : typeof item.timeout_minutes === "number" ? item.timeout_minutes : NaN;
    if (!Number.isInteger(timeout) || timeout < 1 || timeout > 60) throw new CiWorkflowError(`job "${id}": timeout_minutes must be between 1 and 60`);
    out[id] = { id, on, paths: parsePaths(item.paths, dir), as: item.as, ...(secrets_from === undefined ? {} : { secrets_from }), run: parseRun(item.run, id), timeout_minutes: timeout };
  }
  return { version: 1, jobs: out };
}
export function workflowDigest(job: CiJob): string {
  const bytes: string[] = ["gitfacet.workflow.v1\0"];
  for (const [label, values] of [["on", job.on], ["paths", job.paths], ["run", job.run]] as [string, string[]][]) { bytes.push(`${label}\0`); for (const value of values) bytes.push(`${value}\0`); }
  bytes.push("as\0", job.as, "\0", "secrets_from\0", job.secrets_from ?? "", "\0", "timeout_minutes\0", String(job.timeout_minutes));
  return createHash("sha256").update(bytes.join(""), "utf8").digest("hex");
}
export function foldersReadableBy(model: RepoModel, identity: string): string[] {
  const dirs = new Set<string>(["", ...Object.keys(model.perms)]);
  return [...dirs].filter((dir) => resolve(model, identity, dir, "dir").role !== "none").sort();
}
/** Every folder a job may disclose: its workflow's own folder and all that its agent reads. */
export function jobScopeFolders(model: RepoModel, identity: string, workflowDirName: string): string[] {
  return [...new Set([workflowDirName, ...foldersReadableBy(model, identity)])].sort();
}
export function matchesJobPaths(workflowDirName: string, paths: string[], changedPaths: string[]): boolean {
  if (!paths.length) return workflowDirName === "" || changedPaths.some((path) => path === workflowDirName || path.startsWith(`${workflowDirName}/`));
  const escape = (s: string) => s.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*\*/g, "@@DOUBLE@@").replace(/\*/g, "[^/]*").replace(/@@DOUBLE@@/g, ".*").replace(/\?/g, "[^/]");
  return changedPaths.some((path) => paths.some((glob) => new RegExp(`^${escape(glob)}$`).test(path)) || (workflowDirName && new RegExp(`^${escape(workflowDirName)}/.*$`).test(path) && paths.includes(`${workflowDirName}/**`)));
}

export const parseWorkflow = parseCiWorkflow;
export const workflow_digest = workflowDigest;
