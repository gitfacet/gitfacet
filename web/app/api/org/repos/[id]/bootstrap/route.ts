import { compareAndSwapBranch, createMultiFileCommit, GitHubWriteError, loadAclFilesAt, seedEmptyRepoFiles, tryHeadSha, tryRawText, type RepoSource } from "@/lib/github";
import { InstallationTokenError } from "@/lib/github-app";
import { IDENTITIES_PATH, USERS_PATH } from "@/lib/identities";
import { BootstrapError, buildBootstrapInspection, executeRepoBootstrap, validateDirectoryUsername, type BootstrapExecutionInspection } from "@/lib/onboarding-bootstrap";
import { PUSH_FAILURE_TEXT, type PushFailure } from "@/lib/permissions-edit";
import { currentIdentity, currentSession, isOrgAdmin } from "@/lib/server/clerk";
import { appOrigin } from "@/lib/server/http";
import { githubApiUrl, githubWebUrl, gatewayUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { findOrgRepoById } from "@/lib/server/repo-access";
import { issuer } from "@/lib/clerk-issuer";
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
  if (!identity || !repo || !repo.enabled) return null;
  const token = write ? (await tokens().repoToken(repo)).token : await tokens().readToken(repo);
  const [owner, name] = repo.githubRepo.split("/");
  return { session, identity, repo, src: { apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token } };
}

async function inspect(ctx: BootstrapContext, username?: string): Promise<BootstrapExecutionInspection> {
  const issuerUrl = issuer();
  if (!issuerUrl) throw new BootstrapError("issuer_missing", "OIDC issuer is not configured.");
  const sha = await tryHeadSha(ctx.src);
  const [identitiesText, usersText] = sha ? await Promise.all([tryRawText(ctx.src, sha, IDENTITIES_PATH), tryRawText(ctx.src, sha, USERS_PATH)]) : [null, null];
  const needsAclScan = !!sha && identitiesText === null && usersText === null;
  const existingAcl = needsAclScan ? await loadAclFilesAt(ctx.src, sha) : null;
  const workspace = await store.getWorkspaceByOrg(ctx.session.orgId!);
  const gatewayCloneUrl = workspace ? `${gatewayUrl()}/${replicaName(workspace.slug, ctx.repo.githubRepo)}.git` : `${gatewayUrl()}/${ctx.repo.githubRepo}.git`;
  return buildBootstrapInspection({
    owner: ctx.src.owner,
    name: ctx.src.name,
    branch: ctx.src.branch,
    gatewayCloneUrl,
    sha,
    identitiesText,
    usersText,
    hasRootPermissions: existingAcl ? existingAcl.permFiles.some((f) => f.path === ".permissions") : (!sha ? false : null),
    existingAcl,
    identity: { sub: ctx.identity.sub, emails: ctx.identity.emails },
    issuerUrl,
    username,
  });
}

export async function GET(req: Request, ctx: { params: Promise<{ id: string }> }) {
  try {
    const c = await context((await ctx.params).id, false);
    if (!c) return fail(404, "not_found");
    const rawUsername = new URL(req.url).searchParams.get("username") ?? undefined;
    if (rawUsername !== undefined && validateDirectoryUsername(rawUsername)) return fail(400, "invalid_username", validateDirectoryUsername(rawUsername)!);
    const i = await inspect(c, rawUsername);
    return json({
      status: i.status,
      branch: c.repo.defaultBranch,
      memberName: i.memberName ?? i.username,
      isAdmin: i.isAdmin,
      hasRootPermissions: i.hasRootPermissions,
      directoryPath: i.directoryPath,
      canDirectCommit: i.canDirectCommit,
      proposedFiles: i.proposedFiles,
      commitMessage: i.commitMessage,
      agentPrompt: i.agentPrompt,
      ...(i.error ? { error: i.error } : {}),
    });
  } catch (err) {
    if (err instanceof BootstrapError) {
      return fail(err.code === "forbidden" ? 403 : 503, err.code === "forbidden" ? err.code : "unavailable", err.message);
    }
    if (err instanceof GitHubWriteError) {
      if (err.status === 404) return fail(404, "not_found", PUSH_FAILURE_TEXT.not_found);
      return fail(503, "unavailable", PUSH_FAILURE_TEXT.unavailable);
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
      statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
    }, { username: body.username as string | undefined, identity: { sub: c.identity.sub, emails: c.identity.emails }, issuerUrl: issuer(), authorEmail: c.identity.emails[0] });
    if (!result.ok) return fail(result.status, result.error, result.message);
    return json({ ok: true, commitSha: result.commitSha, commitUrl: `${githubWebUrl()}/${c.repo.githubRepo}/commit/${result.commitSha}`, files: result.files, memberName: result.memberName });
  } catch (err) {
    if (err instanceof InstallationTokenError) {
      const f: PushFailure = err.failure !== "unavailable" ? "no_write" : "unavailable";
      return fail(f === "no_write" ? 403 : 503, f, PUSH_FAILURE_TEXT[f]);
    }
    console.error("bootstrap POST:", (err as Error).message);
    return fail(503, "unavailable");
  }
}
