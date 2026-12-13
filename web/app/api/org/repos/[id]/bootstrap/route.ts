import { compareAndSwapBranch, createMultiFileCommit, GitHubWriteError, seedEmptyRepoFiles, tryHeadSha, tryRawText, type RepoSource } from "@/lib/github";
import { BootstrapError, buildBootstrapAgentPrompt, deriveDirectoryUsername, executeRepoBootstrap, inspectRepoBootstrap, planBootstrapFiles, validateDirectoryUsername, type BootstrapExecutionInspection } from "@/lib/onboarding-bootstrap";
import { currentIdentity, currentSession, isOrgAdmin } from "@/lib/server/clerk";
import { appOrigin } from "@/lib/server/http";
import { githubApiUrl, githubWebUrl, gatewayUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { issuer } from "@/lib/clerk-issuer";
import { parseDirectory } from "@/lib/parse";
import { replicaName } from "@/lib/workspace-paths";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";
const json = (body: unknown, status = 200) => Response.json(body, { status, headers: { "Cache-Control": "no-store, private" } });
const fail = (status: number, error: string, message?: string) => json({ error, ...(message ? { message } : {}) }, status);

type BootstrapContext = { session: NonNullable<Awaited<ReturnType<typeof currentSession>>>; identity: NonNullable<Awaited<ReturnType<typeof currentIdentity>>>; repo: NonNullable<Awaited<ReturnType<typeof findOrgRepoById>>>; src: RepoSource };

async function context(id: string, write: boolean): Promise<BootstrapContext | null> {
  const session = await currentSession();
  if (!session?.orgId || !(await isOrgAdmin(session.userId, session.orgId))) return null;
  const identity = await currentIdentity();
  const repo = await findOrgRepoById(session.orgId, id);
  if (!identity || !repo) return null;
  const token = write ? (await tokens().repoToken(repo)).token : await tokens().readToken(repo);
  const [owner, name] = repo.githubRepo.split("/");
  return { session, identity, repo, src: { apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token } };
}

async function inspect(ctx: BootstrapContext, username?: string): Promise<BootstrapExecutionInspection> {
  const issuerUrl = issuer();
  if (!issuerUrl) throw new BootstrapError("issuer_missing", "OIDC issuer is not configured.");
  const sha = await tryHeadSha(ctx.src);
  const [usersText, permissionsText] = sha ? await Promise.all([tryRawText(ctx.src, sha, ".org/users.yaml"), tryRawText(ctx.src, sha, ".permissions")]) : [null, null];
  const existing = usersText ? parseDirectory(usersText).map((e) => e.name) : [];
  const memberName = username ?? deriveDirectoryUsername(ctx.identity.emails[0], existing);
  const result = inspectRepoBootstrap({ hasUsersFile: usersText !== null, usersText, hasRootPermissions: permissionsText !== null, rootPermissionsText: permissionsText, identity: { sub: ctx.identity.sub, emails: ctx.identity.emails }, issuerUrl, isEmptyRepo: !sha });
  const files = result.status === "ready" || result.status === "invalid_directory" ? [] : planBootstrapFiles({ status: result.status, usersText, hasPermissions: permissionsText !== null, identity: { sub: ctx.identity.sub, emails: ctx.identity.emails }, issuerUrl, username: memberName, isEmptyRepo: !sha });
  const workspace = await store.getWorkspaceByOrg(ctx.session.orgId!);
  const gatewayCloneUrl = workspace ? `${gatewayUrl()}/${replicaName(workspace.slug, ctx.repo.githubRepo)}.git` : `${gatewayUrl()}/${ctx.repo.githubRepo}.git`;
  const usersYaml = result.status === "invalid_directory" ? "" : (files.find((f) => f.path === ".org/users.yaml")?.text ?? usersText ?? "");
  const permissionsYaml = files.find((f) => f.path === ".permissions")?.text ?? null;
  const agentPrompt = buildBootstrapAgentPrompt({ owner: ctx.src.owner, name: ctx.src.name, branch: ctx.src.branch, gatewayCloneUrl, identity: { sub: ctx.identity.sub, emails: ctx.identity.emails }, issuerUrl, username: memberName, usersYaml, permissionsYaml, invalidDirectory: result.status === "invalid_directory" });
  return { ...result, sha, username: memberName, proposedFiles: files, commitMessage: `chore(onboarding): initialize GitFacet access for ${memberName}`, agentPrompt };
}

export async function GET(req: Request, ctx: { params: Promise<{ id: string }> }) {
  try {
    const c = await context((await ctx.params).id, false);
    if (!c) return fail(404, "not_found");
    const rawUsername = new URL(req.url).searchParams.get("username") ?? undefined;
    if (rawUsername !== undefined && validateDirectoryUsername(rawUsername)) return fail(400, "invalid_username", validateDirectoryUsername(rawUsername)!);
    const i = await inspect(c, rawUsername);
    return json({ status: i.status, branch: c.repo.defaultBranch, memberName: i.memberName ?? i.username, isAdmin: i.isAdmin, hasRootPermissions: i.hasRootPermissions, canDirectCommit: i.status === "empty_repo" || i.status === "needs_bootstrap" || i.status === "needs_member", proposedFiles: i.proposedFiles, commitMessage: i.commitMessage, agentPrompt: i.agentPrompt });
  } catch (err) {
    if (err instanceof BootstrapError) {
      return fail(err.code === "username_taken" ? 409 : 503, err.code === "username_taken" ? err.code : "unavailable", err.message);
    }
    console.error("bootstrap GET:", (err as Error).message);
    return fail(503, "unavailable");
  }
}

export async function POST(req: Request, ctx: { params: Promise<{ id: string }> }) {
  if (req.headers.get("origin") !== appOrigin(req)) return fail(403, "bad_origin");
  const body = (await req.json().catch(() => null)) as { confirm?: unknown; username?: unknown } | null;
  if (!body || body.confirm !== true || (body.username !== undefined && typeof body.username !== "string")) return fail(400, "invalid_request");
  if (typeof body.username === "string" && validateDirectoryUsername(body.username)) return fail(400, "invalid_username", validateDirectoryUsername(body.username)!);
  try {
    const c = await context((await ctx.params).id, true);
    if (!c) return fail(404, "not_found");
    const result = await executeRepoBootstrap({
      inspect: (username) => inspect(c, username),
      tryHeadSha: () => tryHeadSha(c.src),
      createMultiFileCommit: (parent, files, message, author) => createMultiFileCommit(c.src, parent, files, message, author),
      seedEmptyRepoFiles: (files, message, author) => seedEmptyRepoFiles(c.src, files, message, author),
      compareAndSwapBranch: (before, after) => compareAndSwapBranch(c.src, before, after),
      setRepoEnabled: () => store.setRepoEnabled(c.repo.id, true),
      statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
    }, { username: body.username as string | undefined, identity: { sub: c.identity.sub, emails: c.identity.emails }, issuerUrl: issuer(), authorEmail: c.identity.emails[0] });
    if (!result.ok) return fail(result.status, result.error, result.message);
    return json({ ok: true, commitSha: result.commitSha, commitUrl: `${githubWebUrl()}/${c.repo.githubRepo}/commit/${result.commitSha}`, files: result.files, memberName: result.memberName });
  } catch (err) {
    console.error("bootstrap POST:", (err as Error).message);
    return fail(503, "unavailable");
  }
}
