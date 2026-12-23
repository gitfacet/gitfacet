import { fetchFacetTags } from "@/lib/gateway-facet";
import { issuerUrl } from "@/lib/server/auth";
import { rateLimits } from "@/lib/server/rate-limit";
import { currentIdentity } from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { workspaceMembership } from "@/lib/server/workspace";

const headers = { "Cache-Control": "private, no-store", Vary: "Cookie" };
const fail = (status: number, error: string, message: string, extra = {}) =>
  Response.json({ error, message }, { status, headers: { ...headers, ...extra } });
const notFound = () => fail(404, "not_found", "Not found");

/**
 * The tags the signed-in person can see (ADR-031). The gateway resolves their rights from the
 * default branch, so a tag on hidden content is absent, exactly like a tag that does not exist.
 */
export async function GET(_req: Request, { params }: { params: Promise<{ workspace: string; repoId: string }> }) {
  const identity = await currentIdentity();
  if (!identity) return fail(401, "unauthorized", "Sign in first");
  const { workspace: slug, repoId } = await params;
  const workspace = await workspaceMembership(identity.sub, slug);
  if (!workspace) return notFound();
  const repo = (await store.listWorkspaceRepos(workspace.id)).find((r) => r.id === repoId);
  if (!repo?.enabled || (repo.provisioningState && repo.provisioningState !== "ready")) return notFound();
  const decision = await rateLimits().take("tags.read", `${workspace.id}:${identity.sub}`);
  if (!decision.allowed) return fail(429, "slow_down", "Too many requests", { "Retry-After": String(decision.retryAfter) });

  const repoPath =
    repo.storageProvider === "managed_github"
      ? `${workspace.slug}/${repo.repoSlug}`
      : `${workspace.slug}/gh/${repo.githubRepo}`;
  const found = await fetchFacetTags({
    repoPath,
    caller: { iss: issuerUrl(), sub: identity.sub, emails: identity.emails },
  }).catch(() => null);
  if (!found) return fail(503, "unavailable", "Tags are unavailable right now");
  if (found.status === "unlisted") return notFound();
  if (found.status === "too_many_tags") return fail(409, "too_many_tags", "This repository has too many tags to list");
  return Response.json({ tags: found.tags, messages_truncated: found.messages_truncated ?? false }, { headers });
}
