import { notFound } from "next/navigation";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { flashFrom } from "@/components/dashboard/dashboard-view";
import { AddYourself } from "@/components/onboarding/add-yourself";
import { CopyUserId } from "@/components/team/copy-user-id";
import { InviteForm } from "@/components/team/invite-form";
import {
  IdentitiesPanel,
  type PanelRepo,
} from "@/components/team/identities-panel";
import { PeoplePanel } from "@/components/team/people-panel";
import {
  AddServiceAccount,
  ServiceAccountsPanel,
  type ServiceAccount,
} from "@/components/team/service-accounts-panel";
import { TeamTabs } from "@/components/team/team-tabs";
import { allSeesSomething } from "@/lib/acl";
import { isEmptyRepo, loadRepo, rawText, type RepoSource } from "@/lib/github";
import { IDENTITIES_PATH, USERS_PATH, type Identity } from "@/lib/identities";
import {
  callerIn,
  identitiesAt,
  mayReadDirectory,
} from "@/lib/identities-save";
import { issuer } from "@/lib/issuer";
import { mergePeople } from "@/lib/people";
import type { RepoRecord } from "@/lib/store";
import { teamTab, type TeamTab } from "@/lib/team";
import { repoCloneUrl } from "@/lib/commands";
import { repoPublicId, workspaceSettingsPath } from "@/lib/workspace-paths";
import { currentIdentity, teamClient } from "@/lib/server/session";
import { gatewayUrl, githubApiUrl } from "@/lib/server/env";
import { readTokenForRepo } from "@/lib/server/github-token";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

type Directory =
  | {
      kind: "ok";
      identities: Identity[];
      services: ServiceAccount[];
      me: string | null;
      superAdmin: boolean;
      legacy: boolean;
      /** For a repository admin only, who may read every rule: does a newly listed person see anything? */
      newcomerSees?: boolean;
    }
  | { kind: "unlisted" }
  | { kind: "hidden" }
  | { kind: "error" };

/**
 * The directory of one repository, for the signed-in person: only if they may read the repository
 * root, like `.org/` through the gateway. Rights come from the repository, never the workspace role.
 */
async function directoryFor(repo: RepoRecord): Promise<Directory> {
  let src: RepoSource | null = null;
  try {
    const token = await readTokenForRepo(repo);
    const [owner, name] = repo.githubRepo.split("/");
    src = {
      apiUrl: githubApiUrl(),
      owner,
      name,
      branch: repo.defaultBranch,
      token,
    };
    const source = src;
    const [{ sha, model }, caller] = await Promise.all([
      loadRepo(source),
      currentIdentity(),
    ]);
    if (!caller) return { kind: "hidden" };
    const { me, superAdmin } = callerIn(model, caller);
    if (!mayReadDirectory(model, caller))
      return { kind: me ? "hidden" : "unlisted" };
    // Admin: granted Full access to the root folder (the directory's own `admin` flag is legacy).
    const identities = (
      await identitiesAt(
        { readText: (s, p) => rawText(source, s, p) },
        sha,
        model,
      )
    ).map((i) => ({ ...i, admin: model.org.admins.includes(i.name) }));
    const services = await Promise.all(
      identities
        .filter((i) => i.type === "service")
        .map(async (i) => ({
          name: i.name,
          owner: i.owner,
          machineId: i.sub,
          registered: i.sub
            ? await store.ownsServiceAccount({
                machineId: i.sub,
                workspaceId: repo.workspaceId,
                repoId: repo.id,
              })
            : false,
        })),
    );
    return {
      kind: "ok",
      identities,
      services,
      me,
      superAdmin,
      legacy: model.org.directoryPath === USERS_PATH,
      ...(superAdmin ? { newcomerSees: allSeesSomething(model) } : {}),
    };
  } catch (err) {
    // Nobody is listed in a repository without commits.
    if (src && (await isEmptyRepo(src))) return { kind: "unlisted" };
    console.error("team: directory:", (err as Error).message);
    return { kind: "error" };
  }
}

/**
 * /<workspace>/settings/team, in three tabs: the workspace's people, the service accounts with their
 * client secrets, and who both are in each repository. Names a repository lists that this workspace
 * doesn't manage are left out.
 */
export default async function TeamSettingsPage({
  params,
  searchParams,
}: {
  params: Promise<{ workspace: string }>;
  searchParams: Promise<{
    tab?: string | string[];
    setup?: string;
    github_error?: string;
  }>;
}) {
  const { workspace: slug } = await params;
  const sp = await searchParams;
  const initial = teamTab(sp.tab);
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound();
  const { userId, orgId, orgRole, workspace } = access;
  const admin = orgRole === "org:admin";
  const tc = teamClient();
  const [members, invitations, repos] = await Promise.all([
    tc.listMembers(orgId),
    tc.listInvitations(orgId),
    store
      .listWorkspaceRepos(workspace.id)
      .then((rs) => rs.filter((r) => r.enabled && !(r.storageProvider === "managed_github" && r.provisioningState !== "ready"))),
  ]);
  const directories = await Promise.all(
    repos.map(async (repo) => ({ repo, dir: await directoryFor(repo) })),
  );
  const visible = directories.flatMap(({ repo, dir }) =>
    dir.kind === "ok" ? [{ repo, dir }] : [],
  );
  const names = (kind: Directory["kind"]) =>
    directories
      .filter(({ dir }) => dir.kind === kind)
      .map(({ repo }) => repoPublicId(workspace.slug, repo))
      .join(", ");
  const [unlisted, hidden, failed] = [
    names("unlisted"),
    names("hidden"),
    names("error"),
  ];
  const joinable = admin
    ? directories
        .filter(({ repo, dir }) => repo.storageProvider !== "managed_github" && dir.kind === "unlisted")
        .map(({ repo }) => repo)
    : [];
  const legacy = visible
    .filter(({ dir }) => dir.legacy && dir.superAdmin)
    .map(({ repo }) => repoPublicId(workspace.slug, repo))
    .join(", ");
  const panelRepos: PanelRepo[] = visible.map(({ repo, dir }) => ({
    id: repo.id,
    name: repoPublicId(workspace.slug, repo),
    superAdmin: dir.superAdmin,
    myName: dir.me,
    takenNames: dir.identities.map((i) => i.name),
    ...(dir.newcomerSees !== undefined
      ? { newcomerSees: dir.newcomerSees }
      : {}),
  }));
  const rows = mergePeople(
    { members, invitations },
    visible.map(({ repo, dir }) => ({
      id: repo.id,
      identities: dir.identities,
    })),
    issuer(),
  );
  const agents = visible.flatMap(({ repo, dir }) =>
    dir.services
      .filter((s) => s.registered)
      .map((s) => ({ repoId: repo.id, name: s.name, owner: s.owner })),
  );

  /** Where the reader may create service accounts. */
  const addable = visible
    .filter(({ dir }) => dir.superAdmin)
    .map(({ repo, dir }) => ({
      id: repo.id,
      name: repoPublicId(workspace.slug, repo),
      me: dir.me,
      people: dir.identities
        .filter((i) => i.type === "user")
        .map((i) => i.name),
    }));

  /** Repositories left out of the tables below, and why. Both tabs are mounted: only the open one resumes a GitHub check. */
  const notices = (tab: TeamTab) => (
    <>
      {repos.length === 0 && (
        <p className="text-sm text-muted-foreground">
          No repository is enabled in this workspace yet.
        </p>
      )}
      {joinable.length > 0 && (
        <div className="space-y-2 rounded-lg border bg-muted/30 px-3 py-2 text-sm">
          <p>
            You aren&apos;t set up in{" "}
            {joinable.length === 1 ? "this repository" : "these repositories"}{" "}
            yet, so you can&apos;t clone or see who is. If your GitHub account
            can write to {joinable.length === 1 ? "it" : "them"}, you can add
            yourself.
          </p>
          <ul className="space-y-1">
            {joinable.map((repo) => (
              <li key={repo.id}>
                <AddYourself
                  repoId={repo.id}
                  repoName={repoPublicId(workspace.slug, repo)}
                  from={`${workspaceSettingsPath(workspace.slug, "team")}?tab=${tab}`}
                  resume={sp.setup === repo.id && tab === initial}
                  error={
                    flashFrom({ github_error: sp.github_error })?.text ?? null
                  }
                >
                  <span className="min-w-0 truncate font-mono">
                    {repoPublicId(workspace.slug, repo)}
                  </span>
                </AddYourself>
              </li>
            ))}
          </ul>
        </div>
      )}
      {unlisted && !admin && (
        <div className="rounded-lg border border-dashed px-3 py-2 text-sm text-muted-foreground">
          <p>
            You aren&apos;t listed in{" "}
            <span className="font-mono">{unlisted}</span>, so you can&apos;t
            clone from there or see who is. Ask a repository admin to add you,
            with your user ID:
          </p>
          <p className="flex items-center gap-1">
            <code className="text-xs text-foreground">{userId}</code>
            <CopyUserId id={userId} name="your account" />
          </p>
        </div>
      )}
      {hidden && (
        <p className="text-sm text-muted-foreground">
          You can&apos;t read the root of{" "}
          <span className="font-mono">{hidden}</span>, so who is listed there
          isn&apos;t shown to you.
        </p>
      )}
      {failed && (
        <p className="text-sm text-destructive">
          Couldn&apos;t read <span className="font-mono">{failed}</span> from
          GitHub. Try again in a moment.
        </p>
      )}
    </>
  );

  return (
    <TeamTabs
      initial={initial}
      people={
        <>
          {admin && (
            <Card>
              <CardHeader>
                <CardTitle>Invite people</CardTitle>
                <CardDescription>
                  They&apos;ll get an email to join the workspace, and are added
                  to the repository if you select it.
                </CardDescription>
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
                Who can sign in to this workspace. What they can open is set per
                repository, under Identities.
              </CardDescription>
            </CardHeader>
            <CardContent>
              <PeoplePanel rows={rows} me={userId} workspaceAdmin={admin} />
            </CardContent>
          </Card>
        </>
      }
      services={
        <>
          {addable.length > 0 && (
            <Card>
              <CardHeader>
                <CardTitle>Add a service account</CardTitle>
                <CardDescription>
                  For a CI job or an agent that uses a repository without a
                  person signing in.
                </CardDescription>
              </CardHeader>
              <CardContent>
                <AddServiceAccount repos={addable} />
              </CardContent>
            </Card>
          )}
          <Card>
            <CardHeader>
              <CardTitle>Service accounts</CardTitle>
              <CardDescription>
                Each one belongs to a single repository, and signs in with its
                client ID and a client secret.
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-6">
              {notices("services")}
              {visible.map(({ repo, dir }) => (
                <section
                  key={repo.id}
                  aria-label={repoPublicId(workspace.slug, repo)}
                  className="space-y-2"
                >
                  <h3 className="font-mono text-sm font-medium">
                    {repoPublicId(workspace.slug, repo)}
                  </h3>
                  <ServiceAccountsPanel
                    repoId={repo.id}
                    repoName={repoPublicId(workspace.slug, repo)}
                    accounts={dir.services}
                    me={dir.me}
                    superAdmin={dir.superAdmin}
                    cloneUrl={repoCloneUrl(gatewayUrl(), workspace.slug, repo)}
                  />
                </section>
              ))}
            </CardContent>
          </Card>
        </>
      }
      identities={
        <Card>
          <CardHeader>
            <CardTitle>Identities</CardTitle>
            <CardDescription>
              Who the people and service accounts of this workspace are in each
              repository. To get files, a person needs both a place in the
              workspace and a name in the repository.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            {notices("identities")}
            {legacy && (
              <p className="rounded-lg border border-dashed px-3 py-2 text-xs text-muted-foreground">
                Still using <code>{USERS_PATH}</code>:{" "}
                <span className="font-mono">{legacy}</span>. Your first change
                there renames it to <code>{IDENTITIES_PATH}</code> in the same
                commit.
              </p>
            )}
            {visible.length > 0 && (
              <>
                <IdentitiesPanel
                  people={rows}
                  agents={agents}
                  me={userId}
                  repos={panelRepos}
                />
                <p className="text-xs text-muted-foreground">
                  Names come from the repository&apos;s{" "}
                  <code>{IDENTITIES_PATH}</code>. Each change is one commit
                  pushed to its served branch.
                </p>
              </>
            )}
          </CardContent>
        </Card>
      }
    />
  );
}
