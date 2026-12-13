import "server-only";
import { clerkClient } from "@clerk/nextjs/server";
import { loadRepo, rawBlobText, rawText, type RepoSource } from "@/lib/github";
import { baseName, directoryName, resolve, visibilityMap, type Entry, type RepoModel } from "@/lib/acl";
import { isSafePath, looksBinary } from "@/lib/reader";
import type { RepoRecord, WorkspaceRow } from "@/lib/store";
import { githubApiUrl } from "./env";
import { tokens } from "./github-token";
import { store } from "./store";
import { listUserOrgIds } from "./clerk";

export const MAX_FILE_BYTES = 512 * 1024;
const MAX_SEARCH_FILES = 200;
const MAX_SEARCH_BYTES = 10 * 1024 * 1024;

export type McpIdentity = { userId: string; emails: string[] };
export type ToolResult = { content: [{ type: "text"; text: string }]; isError?: boolean };
export const textResult = (value: unknown, isError = false): ToolResult => ({ content: [{ type: "text", text: typeof value === "string" ? value : JSON.stringify(value) }], ...(isError ? { isError: true } : {}) });

export function enabled(): boolean {
  return process.env.MCP_CONNECTOR_ENABLED === "1" || process.env.MCP_CONNECTOR_ENABLED?.toLowerCase() === "true";
}

export function issuer(): string {
  if (process.env.CLERK_ISSUER) return process.env.CLERK_ISSUER;
  if (process.env.NEXT_PUBLIC_CLERK_FRONTEND_API) return process.env.NEXT_PUBLIC_CLERK_FRONTEND_API;
  if (process.env.CLERK_DOMAIN) return process.env.CLERK_DOMAIN;
  const m = process.env.NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY?.match(/^pk_(?:test|live)_([A-Za-z0-9+/=_-]+)$/);
  if (m) {
    try {
      const host = Buffer.from(m[1], "base64").toString("utf8").replace(/\$$/, "");
      if (/^[a-z0-9.-]+$/i.test(host)) return `https://${host}`;
    } catch { /* malformed publishable key is handled by Clerk elsewhere */ }
  }
  return "";
}

export function protectedResourceUrl(request: Request, workspace: string): string {
  return `${new URL(request.url).origin}/.well-known/oauth-protected-resource/${encodeURIComponent(workspace)}/mcp`;
}

export function unauthorized(request: Request, workspace: string): Response {
  return new Response(null, {
    status: 401,
    headers: { "WWW-Authenticate": `Bearer resource_metadata="${protectedResourceUrl(request, workspace)}"` },
  });
}

/** Verifies only a Clerk OAuth access token and checks live organization membership. */
export async function authenticateMcp(request: Request, workspaceSlug: string): Promise<{ identity: McpIdentity; workspace: WorkspaceRow } | null> {
  try {
    const state = await (await clerkClient()).authenticateRequest(request, { acceptsToken: "oauth_token" });
    const auth = state.isAuthenticated && state.tokenType === "oauth_token" ? state.toAuth() : null;
    if (!auth || !auth.userId) return null;
    const userId = auth.userId;
    const workspace = await store.getWorkspaceBySlug(workspaceSlug);
    if (!workspace) return null;
    const orgIds = await listUserOrgIds(userId);
    if (!orgIds.includes(workspace.clerkOrgId)) return null;
    const user = await (await clerkClient()).users.getUser(userId);
    const emails = user.emailAddresses.filter((e) => e.verification?.status === "verified").map((e) => e.emailAddress);
    return { identity: { userId, emails }, workspace };
  } catch {
    return null;
  }
}

type Loaded = { record: RepoRecord; source: RepoSource; sha: string; model: RepoModel; me: string | null; visibility: Map<string, { role: "read" | "write" | "admin" | "none"; vis: "full" | "traverse" | "hidden" }> };

function sourceFor(record: RepoRecord): RepoSource {
  const [owner, name] = record.githubRepo.split("/");
  return { apiUrl: githubApiUrl(), owner, name, branch: record.defaultBranch, token: "" };
}

async function loaded(record: RepoRecord, identity: McpIdentity): Promise<Loaded> {
  const token = await tokens().readToken(record);
  const source = { ...sourceFor(record), token };
  const { sha, model } = await loadRepo(source);
  const me = directoryName(model.org, identity.userId, identity.emails);
  return { record, source, sha, model, me, visibility: visibilityMap(model, me ?? "") };
}

function errorUnavailable(): ToolResult {
  return textResult("unavailable, try again", true);
}

function safe(args: Record<string, unknown>, key: string): string | undefined {
  const value = args[key];
  return typeof value === "string" ? value : undefined;
}

function notFound(): ToolResult { return textResult("not found", true); }
function repoNotFound(): ToolResult { return textResult("repository not found", true); }

class BlobCache {
  private readonly map = new Map<string, string>();
  constructor(private readonly max = 100) {}
  async get(sha: string, load: () => Promise<string>): Promise<string> {
    const hit = this.map.get(sha);
    if (hit !== undefined) { this.map.delete(sha); this.map.set(sha, hit); return hit; }
    const value = await load();
    this.map.set(sha, value);
    while (this.map.size > this.max) this.map.delete(this.map.keys().next().value as string);
    return value;
  }
}

const blobs = new BlobCache();

function findEntry(model: RepoModel, path: string, type?: "file" | "dir"): Entry | undefined {
  return model.entries.find((e) => e.path === path && (!type || e.type === type));
}

function visibleTarget(ctx: Loaded, path: string, type?: "file" | "dir"): Entry | undefined {
  if (!isSafePath(path)) return undefined;
  const entry = findEntry(ctx.model, path, type);
  if (!entry) return undefined;
  const vis = ctx.visibility.get(path)?.vis;
  if (path !== "" && vis === "hidden") return undefined;
  if (type === "file" && vis !== "full") return undefined;
  return entry;
}

async function readVisible(ctx: Loaded, entry: Entry): Promise<string> {
  if (entry.sha) return blobs.get(entry.sha, () => rawBlobText(ctx.source, entry.sha!));
  return rawText(ctx.source, ctx.sha, entry.path);
}

async function choose(workspace: WorkspaceRow, requested: string | undefined): Promise<RepoRecord | null> {
  const repos = (await store.listWorkspaceRepos(workspace.id)).filter((r) => r.enabled);
  if (!requested && repos.length === 1) return repos[0];
  if (!requested || !/^.+\/.+$/.test(requested)) return null;
  return repos.find((r) => r.githubRepo === requested) ?? null;
}

function logCall(identity: McpIdentity, workspace: string, tool: string, target: string, repo: string, sha: string, outcome: string) {
  console.info(JSON.stringify({ time: new Date().toISOString(), userId: identity.userId, workspace, repo, tool, target, sha, outcome }));
}

export async function callTool(tool: string, args: Record<string, unknown>, workspace: WorkspaceRow, identity: McpIdentity): Promise<ToolResult> {
  const requestedRepo = safe(args, "repo");
  let selected: RepoRecord | null = null;
  let ctx: Loaded | null = null;
  let target = safe(args, "path") || safe(args, "query") || "";
  try {
    if (tool === "whoami") {
      const repos = (await store.listWorkspaceRepos(workspace.id)).filter((r) => r.enabled);
      const out = [];
      for (const record of repos) {
        const loadedRepo = await loaded(record, identity);
        out.push({ repo: record.githubRepo, head: loadedRepo.sha, directory: loadedRepo.me ?? "no access", groups: loadedRepo.me ? Object.entries(loadedRepo.model.org.groups).filter(([, members]) => members.includes(loadedRepo.me!)).map(([name]) => `@${name}`) : [], access: loadedRepo.me ? "directory" : "no access" });
      }
      logCall(identity, workspace.slug, tool, target, repos.map((r) => r.githubRepo).join(","), out.map((r) => (r as { head: string }).head).join(","), "ok");
      return textResult({ workspace: { name: workspace.name, slug: workspace.slug }, repositories: out });
    }
    selected = await choose(workspace, requestedRepo);
    if (!selected) {
      logCall(identity, workspace.slug, tool, target, requestedRepo ?? "", "", "error");
      return repoNotFound();
    }
    ctx = await loaded(selected, identity);
    const base = { repo: selected.githubRepo, head: ctx.sha };
    let result: ToolResult | undefined;
    if (tool === "list_files") {
      const path = safe(args, "path") ?? "";
      const depthRaw = typeof args.depth === "number" ? args.depth : 2;
      const depth = Math.max(0, Math.min(5, Math.floor(depthRaw)));
      target = path;
      if (!visibleTarget(ctx, path, "dir")) result = path === "" && findEntry(ctx.model, "", "dir") ? textResult({ ...base, path, directories: [], files: [] }) : notFound();
      else {
        const directories: unknown[] = [], files: unknown[] = [];
        for (const e of ctx.model.entries) {
          if (!e.path || (path && !(e.path === path || e.path.startsWith(`${path}/`)))) continue;
          const rest = path ? e.path.slice(path.length + 1) : e.path;
          if (!rest || rest.split("/").length > depth) continue;
          const v = ctx.visibility.get(e.path);
          if (!v || v.vis === "hidden") continue;
          const item = { path: e.path, name: baseName(e.path), ...(e.type === "file" ? { size: e.size ?? null } : {}) };
          (e.type === "dir" ? directories : files).push(item);
        }
        result = textResult({ ...base, path, directories, files });
      }
    } else if (tool === "read_file") {
      const path = safe(args, "path") ?? "";
      target = path;
      const entry = visibleTarget(ctx, path, "file");
      if (!entry) result = notFound();
      else if ((entry.size ?? 0) > MAX_FILE_BYTES) result = textResult({ ...base, path, size: entry.size, note: "file exceeds 512 KiB" });
      else {
        const text = await readVisible(ctx, entry);
        if (text.length > MAX_FILE_BYTES) result = textResult({ ...base, path, size: entry.size ?? text.length, note: "file exceeds 512 KiB" });
        else if (looksBinary(text)) result = textResult({ ...base, path, size: entry.size ?? text.length, note: "binary file" });
        else {
          const lines = text.replace(/\r\n?/g, "\n").split("\n");
          const start = Math.max(1, Math.floor(typeof args.start_line === "number" ? args.start_line : 1));
          const max = Math.min(2000, Math.max(1, Math.floor(typeof args.max_lines === "number" ? args.max_lines : 2000)));
          result = textResult({ ...base, path, start_line: start, max_lines: max, total_lines: lines.length, content: lines.slice(start - 1, start - 1 + max).join("\n") });
        }
      }
    } else if (tool === "search") {
      const query = safe(args, "query") ?? "";
      const prefix = safe(args, "path") ?? "";
      target = query;
      if (!query || !isSafePath(prefix)) result = textResult({ ...base, matches: [], truncated: false });
      else if (prefix && !visibleTarget(ctx, prefix, "dir")) result = notFound();
      else {
        let matcher: RegExp;
        try { matcher = args.regex === true ? new RegExp(query, "g") : new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g"); }
        catch { result = textResult("invalid regex", true); matcher = /$a/; }
        if (result === undefined) {
          const matches: unknown[] = []; let bytes = 0; let scanned = 0; let truncated = false;
          for (const entry of ctx.model.entries) {
            if (entry.type !== "file" || (prefix && !(entry.path === prefix || entry.path.startsWith(`${prefix}/`)))) continue;
            if (ctx.visibility.get(entry.path)?.vis !== "full" || (entry.size ?? 0) > MAX_FILE_BYTES) continue;
            if (++scanned > MAX_SEARCH_FILES || bytes > MAX_SEARCH_BYTES) { truncated = true; break; }
            const text = await readVisible(ctx, entry); bytes += text.length;
            if (looksBinary(text)) continue;
            for (const [i, line] of text.replace(/\r\n?/g, "\n").split("\n").entries()) {
              matcher.lastIndex = 0;
              if (matcher.test(line)) { matches.push({ path: entry.path, line: i + 1, snippet: line.slice(0, 200) }); if (matches.length >= 50) { truncated = true; break; } }
            }
            if (matches.length >= 50) break;
          }
          result = textResult({ ...base, query, matches, truncated });
        }
      }
    } else if (tool === "explain_access") {
      const path = safe(args, "path") ?? "";
      target = path;
      const entry = findEntry(ctx.model, path);
      const visible = entry && ctx.visibility.get(path)?.vis !== "hidden" && (entry.type === "dir" || ctx.visibility.get(path)?.vis === "full");
      if (!visible) result = notFound();
      else {
        const r = resolve(ctx.model, ctx.me ?? "", path, entry!.type);
        const grant = [...r.steps].reverse().find((s) => s.kind === "grant");
        const permissionVisible = grant && ctx.visibility.get(grant.source.replace(/\/.permissions$/, ""))?.vis !== "hidden";
        result = textResult({ ...base, path, role: r.role, ...(permissionVisible && grant ? { granted_by: { file: grant.source, line: grant.line, principal: grant.text.match(/"([^\"]+)"/)?.[1] } } : {}) });
      }
    } else result = textResult("unknown tool", true);
    if (!result) result = errorUnavailable();
    logCall(identity, workspace.slug, tool, target, selected.githubRepo, ctx.sha, result.isError ? "error" : "ok");
    return result;
  } catch {
    logCall(identity, workspace.slug, tool, target, selected?.githubRepo ?? requestedRepo ?? "", ctx?.sha ?? "", "unavailable");
    return errorUnavailable();
  }
}
