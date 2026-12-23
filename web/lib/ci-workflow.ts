import { createHash } from "node:crypto";
import { isAlias, isCollection, isScalar, parseDocument, visit } from "yaml";
import type { RepoModel } from "./acl.ts";
import { resolve } from "./acl.ts";
import { safeJobEnvName } from "./ci-secret-policy.ts";

export type CiTrigger = "push:main" | "push:branch" | "pull_request";
export type CiJob = {
  id?: string;
  on: CiTrigger[];
  paths: string[];
  as: string;
  secrets_from?: string;
  run: string[];
  timeout_minutes: number;
  /** Workflow v2. Every label is required; absent means DEFAULT_RUNS_ON. */
  runs_on?: string[];
  /** Workflow v2. OCI image, external runner pools only. */
  image?: string;
  /** Workflow v2. Non-secret environment. */
  env?: Record<string, string>;
};
export type CiWorkflow = { version: 1; jobs: Record<string, CiJob> };
export class CiWorkflowError extends Error { constructor(message: string) { super(message); this.name = "CiWorkflowError"; } }
const MAX_BYTES = 64 * 1024;
export const DEFAULT_RUNS_ON = "managed:small";
export const MANAGED_SIZES = ["managed:small", "managed:medium", "managed:large"] as const;
export type ManagedSize = (typeof MANAGED_SIZES)[number];
export const RUNNER_LABEL = /^[a-z0-9][a-z0-9._:-]{0,63}$/;
export const MAX_RUNNER_LABELS = 8;
const MAX_ENV_ENTRIES = 50;
const MAX_ENV_VALUE_BYTES = 4096;
// [host[:port]/]path[:tag][@sha256:hex]: the OCI distribution grammar in ASCII. The first segment
// is a host only when it is "localhost" or contains "." or ":".
const HOST = "[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?";
const COMPONENT = "[a-z0-9]+(?:(?:\\.|__?|-+)[a-z0-9]+)*";
const IMAGE = new RegExp(`^(?:(?=localhost/|[^/]*[.:])${HOST}(?:\\.${HOST})*(?::[0-9]{1,5})?/)?${COMPONENT}(?:/${COMPONENT})*(?::[A-Za-z0-9_][A-Za-z0-9_.-]{0,127})?(?:@sha256:[0-9a-f]{64})?$`);
export const validImage = (value: unknown): value is string => typeof value === "string" && value.length <= 512 && IMAGE.test(value);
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
function parseRunsOn(raw: unknown, id: string): string[] {
  const labels = typeof raw === "string" ? [raw] : raw;
  if (!Array.isArray(labels) || !labels.length || labels.length > MAX_RUNNER_LABELS) throw new CiWorkflowError(`job "${id}": runs_on must be a label or a list of 1 to ${MAX_RUNNER_LABELS} labels`);
  if (labels.some((label) => typeof label !== "string" || !RUNNER_LABEL.test(label))) throw new CiWorkflowError(`job "${id}": runs_on has an invalid label`);
  if (new Set(labels).size !== labels.length) throw new CiWorkflowError(`job "${id}": runs_on has a duplicate label`);
  if (labels.some((label) => label.startsWith("managed:")) && !(labels.length === 1 && MANAGED_SIZES.includes(labels[0]))) throw new CiWorkflowError(`job "${id}": a managed runner is exactly one of ${MANAGED_SIZES.join(", ")}`);
  return labels;
}
function parseEnv(raw: unknown, id: string): Record<string, string> {
  const entries = Object.entries(object(raw, `job "${id}": env`));
  if (entries.length > MAX_ENV_ENTRIES) throw new CiWorkflowError(`job "${id}": env must have at most ${MAX_ENV_ENTRIES} entries`);
  for (const [name, value] of entries) {
    if (!safeJobEnvName(name)) throw new CiWorkflowError(`job "${id}": env has an invalid or reserved name`);
    // eslint-disable-next-line no-control-regex
    if (typeof value !== "string" || Buffer.byteLength(value) > MAX_ENV_VALUE_BYTES || /[\x00-\x08\x0b-\x1f\x7f]/.test(value)) throw new CiWorkflowError(`job "${id}": env "${name}" must be a string of at most ${MAX_ENV_VALUE_BYTES} bytes without control characters`);
  }
  return Object.fromEntries(entries) as Record<string, string>;
}
export const jobRunsOn = (job: CiJob): string[] => job.runs_on ?? [DEFAULT_RUNS_ON];
/** The managed machine size of a job, or null when it targets an external runner pool. */
export function managedSize(job: CiJob): ManagedSize | null {
  const [label] = jobRunsOn(job);
  return MANAGED_SIZES.find((size) => size === label) ?? null;
}
/** `env` must not hide a secret of `secrets_from`. Declarations change without the workflow. */
export function envShadowsSecret(job: CiJob, model: RepoModel): boolean {
  const declared = job.secrets_from ? model.perms[job.secrets_from]?.folder.secrets_ci ?? [] : [];
  return declared.some((name) => Object.hasOwn(job.env ?? {}, name));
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
    keys(item, ["on", "paths", "as", "secrets_from", "run", "timeout_minutes", "runs_on", "image", "env"], `job "${id}"`);
    const onRaw = typeof item.on === "string" ? [item.on] : item.on;
    if (!Array.isArray(onRaw) || !onRaw.length || onRaw.some((x: unknown) => typeof x !== "string" || !triggers.has(x as CiTrigger))) throw new CiWorkflowError(`job "${id}": invalid trigger`);
    const on = onRaw as CiTrigger[];
    if (new Set(on).size !== on.length) throw new CiWorkflowError(`job "${id}": duplicate trigger`);
    if (typeof item.as !== "string" || !/^agent-[a-z0-9][a-z0-9._-]*$/.test(item.as)) throw new CiWorkflowError(`job "${id}": as must name a service identity`);
    const secrets_from = item.secrets_from === undefined ? undefined : item.secrets_from;
    if (secrets_from !== undefined && (typeof secrets_from !== "string" || !validFolder(secrets_from))) throw new CiWorkflowError(`job "${id}": invalid secrets_from folder`);
    const timeout: number = item.timeout_minutes === undefined ? 15 : typeof item.timeout_minutes === "number" ? item.timeout_minutes : NaN;
    if (!Number.isInteger(timeout) || timeout < 1 || timeout > 60) throw new CiWorkflowError(`job "${id}": timeout_minutes must be between 1 and 60`);
    if (item.image !== undefined && !validImage(item.image)) throw new CiWorkflowError(`job "${id}": image must be an OCI image reference`);
    const v2 = {
      ...(item.runs_on === undefined ? {} : { runs_on: parseRunsOn(item.runs_on, id) }),
      ...(item.image === undefined ? {} : { image: item.image as string }),
      ...(item.env === undefined ? {} : { env: parseEnv(item.env, id) }),
    };
    out[id] = { id, on, paths: parsePaths(item.paths, dir), as: item.as, ...(secrets_from === undefined ? {} : { secrets_from }), run: parseRun(item.run, id), timeout_minutes: timeout, ...v2 };
  }
  return { version: 1, jobs: out };
}
/** v2 layout, identical to workflow_digest_v2 in Rust: each field's label, its number of values,
 * and each value preceded by its byte length, all NUL-terminated. */
function workflowDigestV2(job: CiJob): string {
  const env = Object.entries(job.env ?? {}).sort(([a], [b]) => (a < b ? -1 : 1)).flat();
  const fields: [string, string[]][] = [
    ["on", job.on], ["paths", job.paths], ["run", job.run], ["as", [job.as]],
    ["secrets_from", job.secrets_from === undefined ? [] : [job.secrets_from]],
    ["timeout_minutes", [String(job.timeout_minutes)]], ["runs_on", job.runs_on ?? []],
    ["image", job.image === undefined ? [] : [job.image]], ["env", env],
  ];
  const text = fields.map(([label, values]) => `${label}\0${values.length}\0` + values.map((value) => `${Buffer.byteLength(value)}\0${value}\0`).join("")).join("");
  return createHash("sha256").update("gitfacet.workflow.v2\0" + text, "utf8").digest("hex");
}
export function workflowDigest(job: CiJob): string {
  if (job.runs_on || job.image !== undefined || job.env) return workflowDigestV2(job);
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
