import Link from "next/link";
import { notFound } from "next/navigation";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { IdentitiesPanel, type PanelIdentity } from "@/components/team/identities-panel";
import { InviteForm } from "@/components/team/invite-form";
import { TeamList } from "@/components/team/team-list";
import { loadRepo, rawText, type RepoSource } from "@/lib/github";
import { IDENTITIES_PATH } from "@/lib/identities";
import { callerIn, identitiesAt, mayReadDirectory } from "@/lib/identities-save";
import type { RepoRecord } from "@/lib/store";
import { cn } from "@/lib/utils";
import { replicaName } from "@/lib/workspace-paths";
import { currentIdentity, teamClient } from "@/lib/server/session";
import { gatewayUrl, githubApiUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

type Directory =
  | { kind: "ok"; props: Omit<React.ComponentProps<typeof IdentitiesPanel>, "repoId" | "repoName" | "cloneUrl"> }
  | { kind: "hidden" }
  | { kind: "error" };

/**
 * The directory of one repository, for the signed-in person: only if they may read the repository
 * root, like `.org/` through the gateway. Rights come from the repository, never the workspace role.
 */
async function directoryFor(repo: RepoRecord): Promise<Directory> {
  try {
    const token = await tokens().readToken(repo);
    const [owner, name] = repo.githubRepo.split("/");
    const src: RepoSource = { apiUrl: githubApiUrl(), owner, name, branch: repo.defaultBranch, token };
    const [{ sha, model }, caller] = await Promise.all([loadRepo(src), currentIdentity()]);
    if (!caller || !mayReadDirectory(model, caller)) return { kind: "hidden" };
    const identities = await identitiesAt({ readText: (s, p) => rawText(src, s, p) }, sha, model);
    const { me, superAdmin } = callerIn(model, caller);
    const list: PanelIdentity[] = await Promise.all(
      identities.map(async (i) =>
        i.type === "service"
          ? {
              name: i.name,
              type: "service",
              admin: false,
              bound: !!i.sub,
              owner: i.owner,
              machineId: i.sub,
              machineRegistered: i.sub ? await store.ownsServiceAccount({ machineId: i.sub, workspaceId: repo.workspaceId, repoId: repo.id }) : false,
            }
          : { name: i.name, type: "user", admin: i.admin, bound: !!i.sub, email: i.email },
      ),
    );
    return { kind: "ok", props: { directoryPath: model.org.directoryPath ?? null, identities: list, me, superAdmin } };
  } catch (err) {
    console.error("team: directory:", (err as Error).message);
    return { kind: "error" };
  }
}

/** /<workspace>/settings/team: members and invitations, then each repository's identities. */
export default async function TeamSettingsPage({
  params,
  searchParams,
}: {
  params: Promise<{ workspace: string }>;
  searchParams: Promise<{ repo?: string }>;
}) {
  const { workspace: slug } = await params;
  const { repo: repoParam } = await searchParams;
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound();
  const { userId, orgId, orgRole, workspace } = access;
  const admin = orgRole === "org:admin";
  const tc = teamClient();
  const [members, invitations, repos] = await Promise.all([
    tc.listMembers(orgId),
    tc.listInvitations(orgId),
    store.listWorkspaceRepos(workspace.id).then((rs) => rs.filter((r) => r.enabled)),
  ]);
  const repo = repos.find((r) => r.id === repoParam) ?? repos[0];
  const directory = repo ? await directoryFor(repo) : null;

  return (
    <>
      {admin && (
        <Card>
          <CardHeader>
            <CardTitle>Invite people</CardTitle>
            <CardDescription>They&apos;ll get an email to join the workspace, then clone what their rights allow.</CardDescription>
          </CardHeader>
          <CardContent>
            <InviteForm />
          </CardContent>
        </Card>
      )}
      <section className="space-y-2">
        <h2 className="text-sm font-medium">
          {members.length} member{members.length === 1 ? "" : "s"}
          {invitations.length > 0 && ` · ${invitations.length} invitation${invitations.length === 1 ? "" : "s"} pending`}
        </h2>
        <TeamList team={{ members, invitations }} admin={admin} me={userId} />
      </section>

      {repo && (
        <Card>
          <CardHeader>
            <CardTitle>Identities</CardTitle>
            <CardDescription>
              People and service accounts of <span className="font-mono">{repo.githubRepo}</span>, from <code>{IDENTITIES_PATH}</code>. Each
              change is committed and pushed to <span className="font-mono">{repo.defaultBranch}</span>.
            </CardDescription>
            {repos.length > 1 && (
              <nav aria-label="Repository" className="flex flex-wrap gap-1 pt-2">
                {repos.map((r) => (
                  <Link
                    key={r.id}
                    href={`?repo=${r.id}`}
                    className={cn("rounded-md border px-2 py-0.5 font-mono text-xs", r.id === repo.id ? "bg-muted" : "text-muted-foreground hover:bg-muted/60")}
                  >
                    {r.githubRepo}
                  </Link>
                ))}
              </nav>
            )}
          </CardHeader>
          <CardContent>
            {directory?.kind === "ok" && (
              <IdentitiesPanel
                repoId={repo.id}
                repoName={repo.githubRepo}
                cloneUrl={`${gatewayUrl()}/${replicaName(workspace.slug, repo.githubRepo)}.git`}
                {...directory.props}
              />
            )}
            {directory?.kind === "hidden" && (
              <p className="text-sm text-muted-foreground">You can&apos;t read this repository&apos;s root, so its directory isn&apos;t shown to you.</p>
            )}
            {directory?.kind === "error" && <p className="text-sm text-destructive">Couldn&apos;t read the repository from GitHub. Try again in a moment.</p>}
          </CardContent>
        </Card>
      )}
    </>
  );
}
