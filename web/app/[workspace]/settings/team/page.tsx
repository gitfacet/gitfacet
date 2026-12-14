import { notFound } from "next/navigation";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { CopyUserId } from "@/components/team/copy-user-id";
import { InviteForm } from "@/components/team/invite-form";
import { PeoplePanel, type PanelRepo } from "@/components/team/people-panel";
import { ServiceAccountsPanel, type ServiceAccount } from "@/components/team/service-accounts-panel";
import { loadRepo, rawText, type RepoSource } from "@/lib/github";
import { IDENTITIES_PATH, USERS_PATH, type Identity } from "@/lib/identities";
import { callerIn, identitiesAt, mayReadDirectory } from "@/lib/identities-save";
import { issuer } from "@/lib/issuer";
import { mergePeople } from "@/lib/people";
import type { RepoRecord } from "@/lib/store";
import { replicaName } from "@/lib/workspace-paths";
import { currentIdentity, teamClient } from "@/lib/server/session";
import { gatewayUrl, githubApiUrl } from "@/lib/server/env";
import { tokens } from "@/lib/server/github-token";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

type Directory =
  | { kind: "ok"; identities: Identity[]; services: ServiceAccount[]; me: string | null; superAdmin: boolean; legacy: boolean }
  | { kind: "unlisted" }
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
    if (!caller) return { kind: "hidden" };
    const { me, superAdmin } = callerIn(model, caller);
    if (!mayReadDirectory(model, caller)) return { kind: me ? "hidden" : "unlisted" };
    const identities = await identitiesAt({ readText: (s, p) => rawText(src, s, p) }, sha, model);
    const services = await Promise.all(
      identities
        .filter((i) => i.type === "service")
        .map(async (i) => ({
          name: i.name,
          owner: i.owner,
          machineId: i.sub,
          registered: i.sub ? await store.ownsServiceAccount({ machineId: i.sub, workspaceId: repo.workspaceId, repoId: repo.id }) : false,
        })),
    );
    return { kind: "ok", identities, services, me, superAdmin, legacy: model.org.directoryPath === USERS_PATH };
  } catch (err) {
    console.error("team: directory:", (err as Error).message);
    return { kind: "error" };
  }
}

/** /<workspace>/settings/team: the workspace's people and who they are in each repository, then each repository's service accounts. */
export default async function TeamSettingsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const { workspace: slug } = await params;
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
  const directories = await Promise.all(repos.map(async (repo) => ({ repo, dir: await directoryFor(repo) })));
  const visible = directories.flatMap(({ repo, dir }) => (dir.kind === "ok" ? [{ repo, dir }] : []));
  const names = (kind: Directory["kind"]) => directories.filter(({ dir }) => dir.kind === kind).map(({ repo }) => repo.githubRepo).join(", ");
  const [unlisted, hidden, failed] = [names("unlisted"), names("hidden"), names("error")];
  const legacy = visible.filter(({ dir }) => dir.legacy && dir.superAdmin).map(({ repo }) => repo.githubRepo).join(", ");
  const panelRepos: PanelRepo[] = visible.map(({ repo, dir }) => ({
    id: repo.id,
    name: repo.githubRepo,
    superAdmin: dir.superAdmin,
    myName: dir.me,
    takenNames: dir.identities.map((i) => i.name),
  }));
  const rows = mergePeople({ members, invitations }, visible.map(({ repo, dir }) => ({ id: repo.id, identities: dir.identities })), issuer());

  return (
    <>
      {admin && (
        <Card>
          <CardHeader>
            <CardTitle>Invite people</CardTitle>
            <CardDescription>They&apos;ll get an email to join the workspace. You can then add them to repositories.</CardDescription>
          </CardHeader>
          <CardContent>
            <InviteForm repos={panelRepos.filter((r) => r.superAdmin)} />
          </CardContent>
        </Card>
      )}

      <Card>
        <CardHeader>
          <CardTitle>People</CardTitle>
          <CardDescription>
            To get files, someone needs both: a place in the workspace to sign in, and a name in the repository to receive rights.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          {unlisted && (
            <div className="rounded-lg border border-dashed px-3 py-2 text-sm text-muted-foreground">
              <p>
                You aren&apos;t listed in <span className="font-mono">{unlisted}</span>, so you can&apos;t clone from there or see who is. Ask a super-admin to add
                you, with your user ID:
              </p>
              <p className="flex items-center gap-1">
                <code className="text-xs text-foreground">{userId}</code>
                <CopyUserId id={userId} name="your account" />
              </p>
            </div>
          )}
          {hidden && (
            <p className="text-sm text-muted-foreground">
              You can&apos;t read the root of <span className="font-mono">{hidden}</span>, so who is listed there isn&apos;t shown to you.
            </p>
          )}
          {failed && (
            <p className="text-sm text-destructive">
              Couldn&apos;t read <span className="font-mono">{failed}</span> from GitHub. Try again in a moment.
            </p>
          )}
          {legacy && (
            <p className="rounded-lg border border-dashed px-3 py-2 text-xs text-muted-foreground">
              Still using <code>{USERS_PATH}</code>: <span className="font-mono">{legacy}</span>. Your first change there renames it to <code>{IDENTITIES_PATH}</code> in
              the same commit.
            </p>
          )}
          <PeoplePanel
            rows={rows}
            me={userId}
            workspaceAdmin={admin}
            repos={panelRepos}
          />
          {visible.length > 0 && (
            <p className="text-xs text-muted-foreground">
              Names in a repository come from its <code>{IDENTITIES_PATH}</code>. Each change is one commit pushed to its served branch.
            </p>
          )}
        </CardContent>
      </Card>

      {visible.length > 0 && (
        <Card>
          <CardHeader>
            <CardTitle>Service accounts</CardTitle>
            <CardDescription>CI jobs and agents that use a repository without a person signing in. Each one belongs to a single repository.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-6">
            {visible.map(({ repo, dir }) => (
              <section key={repo.id} aria-label={repo.githubRepo} className="space-y-2">
                <h3 className="font-mono text-sm font-medium">{repo.githubRepo}</h3>
                <ServiceAccountsPanel
                  repoId={repo.id}
                  repoName={repo.githubRepo}
                  accounts={dir.services}
                  people={dir.identities.filter((i) => i.type === "user").map((i) => i.name)}
                  me={dir.me}
                  superAdmin={dir.superAdmin}
                  cloneUrl={`${gatewayUrl()}/${replicaName(workspace.slug, repo.githubRepo)}.git`}
                />
              </section>
            ))}
          </CardContent>
        </Card>
      )}
    </>
  );
}
