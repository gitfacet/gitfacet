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
import type { PanelRepo } from "@/components/team/add-to-repos";
import { PeoplePanel } from "@/components/team/people-panel";
import type { TeamDirectory as Directory } from "@/lib/team-directory";
import { DIRECTORY_ALIAS } from "@/lib/identities";
import { issuer } from "@/lib/issuer";
import { mergePeople } from "@/lib/people";
import type { RepoRecord } from "@/lib/store";
import { repoPublicId, repoReaderPath, workspaceSettingsPath } from "@/lib/workspace-paths";
import { teamClient } from "@/lib/server/session";
import { readTeamDirectory } from "@/lib/server/reader";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/**
 * The directory of one repository, for the signed-in person: only if they may read the repository
 * root, like `.org/` through the gateway. Rights come from the repository, never the workspace role.
 */
async function directoryFor(repo: RepoRecord, workspaceSlug: string): Promise<Directory> {
  try {
    return await readTeamDirectory(repo, workspaceSlug);
  } catch (error) {
    console.error("team: directory:", (error as Error).message);
    return { kind: "error" };
  }
}

/**
 * /<workspace>/settings/team: the people of the workspace, and the repositories each of them is in.
 * Who they are there, and service accounts, are managed in the repository (`.org/identities`).
 */
export default async function TeamSettingsPage({
  params,
  searchParams,
}: {
  params: Promise<{ workspace: string }>;
  searchParams: Promise<{
    setup?: string;
    github_error?: string;
  }>;
}) {
  const { workspace: slug } = await params;
  const sp = await searchParams;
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
    repos.map(async (repo) => ({ repo, dir: await directoryFor(repo, workspace.slug) })),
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
  const panelRepos: PanelRepo[] = visible.filter(({ dir }) => dir.superAdmin).map(({ repo, dir }) => ({
    id: repo.id,
    name: repoPublicId(workspace.slug, repo),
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
  /** Repositories the reader can't see the people of, and why. */
  const notices = (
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
                  from={workspaceSettingsPath(workspace.slug, "team")}
                  resume={sp.setup === repo.id}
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
    <>
      {admin && (
        <Card>
          <CardHeader>
            <CardTitle>Add members</CardTitle>
            <CardDescription>
              Email them an invitation to join the workspace, or add them
              without an email and share the link yourself. They&apos;re
              added to the repository if you select it.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <InviteForm repos={panelRepos} />
          </CardContent>
        </Card>
      )}
      <Card>
        <CardHeader>
          <CardTitle>People</CardTitle>
          <CardDescription>
            Who can sign in to this workspace, and the name each person has in
            the repositories you can see. Open a repository to add or remove
            people there.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <PeoplePanel
            rows={rows}
            me={userId}
            workspaceAdmin={admin}
            repos={visible.map(({ repo }) => ({
              id: repo.id,
              name: repoPublicId(workspace.slug, repo),
              href: repoReaderPath(workspace.slug, repo, DIRECTORY_ALIAS),
            }))}
          />
          {notices}
        </CardContent>
      </Card>
    </>
  );
}
