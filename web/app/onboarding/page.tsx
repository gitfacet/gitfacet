import Link from "next/link";
import { redirect } from "next/navigation";
import { requireSession } from "@/lib/server/session";
import { ArrowRight, CheckCircle2, ExternalLink, FolderGit2, PartyPopper, Plus, Users } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from "@/components/ui/card";
import { CopyCommand } from "@/components/dashboard/copy-command";
import { SyncButton } from "@/components/dashboard/actions";
import { flashFrom } from "@/components/dashboard/dashboard-view";
import { Stepper } from "@/components/onboarding/stepper";
import { CreateWorkspace } from "@/components/workspace/create-workspace";
import { InviteForm } from "@/components/team/invite-form";
import { TeamList } from "@/components/team/team-list";
import { CreateMemory } from "@/components/onboarding/create-memory";
import { RepoRow } from "@/components/onboarding/repo-row";
import { repoCommands } from "@/lib/commands";
import { replicaName } from "@/lib/workspace-paths";
import { onboarding } from "@/lib/onboarding";
import { loadOrgView, type OrgView } from "@/lib/org";
import type { Team } from "@/lib/team";
import { getOrg, listUserOrgIds, teamClient } from "@/lib/server/session";
import { canCreateWorkspace } from "@/lib/server/admin";
import { gatewayUrl, githubWebUrl } from "@/lib/server/env";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

type Search = { step?: string; setup?: string; connected?: string; github?: string; github_error?: string };

/** The GitHub App is usable only once all its variables are set. */
const githubAppConfigured = () =>
  ["GITHUB_APP_ID", "GITHUB_APP_SLUG", "GITHUB_APP_PRIVATE_KEY", "GITHUB_APP_CLIENT_ID", "GITHUB_APP_CLIENT_SECRET", "GITHUB_STATE_SECRET"].every(
    (k) => !!process.env[k],
  );

export default async function OnboardingPage({ searchParams }: { searchParams: Promise<Search> }) {
  const params = await searchParams;
  const { userId, orgId, orgRole } = await requireSession();
  // Invited members have nothing to set up and go straight to the dashboard
  // (with a GitFacet enrollment, they may still create a workspace of their own).
  if (orgId && orgRole !== "org:admin" && params.step !== "workspace") redirect("/");

  let view: OrgView = { workspace: null, installations: [] };
  let team: Team = { members: [], invitations: [] };
  let orgName = "";
  let hasOtherOrgs = false;
  if (orgId) {
    const tc = teamClient();
    const [v, members, invitations, org] = await Promise.all([loadOrgView(orgId, store), tc.listMembers(orgId), tc.listInvitations(orgId), getOrg(orgId)]);
    view = v;
    team = { members, invitations };
    orgName = org.name;
  } else {
    hasOtherOrgs = (await listUserOrgIds(userId)).length > 0;
  }

  const repos = view.installations.flatMap((i) => i.repos);
  const enabled = repos.filter((r) => r.enabled);
  const { current, steps } = onboarding(
    { hasOrg: !!orgId, installations: view.installations.length, enabledRepos: enabled.length, teamSize: team.members.length + team.invitations.length },
    params.step,
  );
  const flash = flashFrom(params);

  return (
    <main className="mx-auto w-full max-w-3xl space-y-8 px-4 py-8 sm:px-6 sm:py-12">
      <div className="space-y-1">
        <p className="text-sm text-muted-foreground">Getting started{orgName && ` · ${orgName}`}</p>
        <h1 className="text-2xl font-semibold tracking-tight">Your repositories, filtered for everyone on your team</h1>
      </div>
      <Stepper steps={steps} />

      {flash && (
        <div
          role={flash.kind === "error" ? "alert" : "status"}
          className={
            flash.kind === "error"
              ? "rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-3 text-sm text-destructive"
              : "rounded-lg border bg-muted px-4 py-3 text-sm"
          }
        >
          {flash.text}
        </div>
      )}

      {current === "workspace" && <WorkspaceStep showExisting={!orgId && hasOtherOrgs} canCreate={await canCreateWorkspace()} />}
      {current === "github" && <GithubStep view={view} configured={githubAppConfigured()} />}
      {current === "repos" && <ReposStep view={view} enabledCount={enabled.length} setup={params.setup} viewer={{ userId, workspaceId: view.workspace?.id ?? "" }} />}
      {current === "team" && <TeamStep team={team} me={userId} />}
      {current === "done" && <DoneStep repos={enabled.map((r) => r.githubRepo)} workspace={view.workspace?.slug ?? null} gateway={gatewayUrl()} invited={team.invitations.length} />}
    </main>
  );
}

function WorkspaceStep({ showExisting, canCreate }: { showExisting: boolean; canCreate: boolean }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>{canCreate ? "Create your team\u2019s workspace" : "Workspaces are invite-only during the beta"}</CardTitle>
        <CardDescription>
          {canCreate ? (
            "A workspace groups your GitHub repositories and the people who can access them. Name it after your team or company."
          ) : (
            <>
              To join your team&apos;s workspace, ask one of its admins for an invitation. To create a workspace for your organization,{" "}
              <Link href="/request-access" className="font-medium text-foreground underline underline-offset-4">
                request access
              </Link>
              .
            </>
          )}
        </CardDescription>
      </CardHeader>
      <CardContent>
        <CreateWorkspace showExisting={showExisting} canCreate={canCreate} />
      </CardContent>
    </Card>
  );
}

function GithubStep({ view, configured }: { view: OrgView; configured: boolean }) {
  const connected = view.installations.length > 0;
  return (
    <Card>
      <CardHeader>
        <CardTitle>Connect GitHub</CardTitle>
        <CardDescription>
          Install the GitFacet app on your GitHub account or organization. You&apos;ll pick which repositories to share next: nothing is
          exposed without your say-so.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        {connected && (
          <ul className="divide-y rounded-lg border">
            {view.installations.map((i) => (
              <li key={i.installationId} className="flex items-center gap-3 px-3 py-2.5">
                <CheckCircle2 className="size-4 text-emerald-600" />
                <span className="font-mono text-sm">{i.accountLogin}</span>
                <Badge variant="outline">{i.accountType === "Organization" ? "Organization" : "Personal account"}</Badge>
                <span className="ml-auto text-xs text-muted-foreground">
                  {i.repos.length} repo{i.repos.length === 1 ? "" : "s"}
                </span>
              </li>
            ))}
          </ul>
        )}
        <ul className="space-y-1.5 text-sm text-muted-foreground">
          <li>• Read and write access to the contents of the repositories you choose, and nothing else.</li>
          <li>• No personal token is stored: GitFacet acts with the app&apos;s own identity.</li>
        </ul>
        {!configured && (
          <p role="alert" className="rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-sm text-amber-800 dark:text-amber-300">
            The GitHub app isn&apos;t configured on this server yet.
          </p>
        )}
      </CardContent>
      <CardFooter className="flex flex-wrap gap-2">
        {configured && (
          <a href="/api/github/install?next=onboarding" className={buttonVariants({ size: "lg", variant: connected ? "outline" : "default" })}>
            {connected ? <Plus /> : <FolderGit2 />}
            {connected ? "Connect another account" : "Connect GitHub"}
          </a>
        )}
        {connected && (
          <Link href="/onboarding?step=repos" className={buttonVariants({ size: "lg" })}>
            Choose repositories
            <ArrowRight />
          </Link>
        )}
      </CardFooter>
    </Card>
  );
}

function ReposStep({ view, enabledCount, setup, viewer }: { view: OrgView; enabledCount: number; setup?: string; viewer: { userId: string; workspaceId: string } }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>Choose the repositories to share</CardTitle>
        <CardDescription>
          Turn on the repositories to serve, then add yourself to each one. Members can clone them, filtered by their rights (<code>.permissions</code> files).
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-5">
        {view.installations.map((inst) => (
          <section key={inst.installationId} className="space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h3 className="font-mono text-sm font-medium">{inst.accountLogin}</h3>
              <div className="flex items-center gap-2">
                <a href={inst.htmlUrl} target="_blank" rel="noreferrer" className={buttonVariants({ variant: "ghost", size: "sm" })}>
                  Add repositories on GitHub <ExternalLink />
                </a>
                <SyncButton installationId={inst.installationId} label="Refresh" />
              </div>
            </div>
            {inst.repos.length === 0 ? (
              <p className="rounded-lg border border-dashed px-3 py-6 text-center text-sm text-muted-foreground">
                No repositories are accessible for this account yet. Add some on GitHub, then refresh.
              </p>
            ) : (
              <ul className="divide-y rounded-lg border">
                {inst.repos.map((r) => (
                  <RepoRow key={r.id} repo={r} openSetup={r.id === setup} viewer={viewer} />
                ))}
              </ul>
            )}
          </section>
        ))}
        <CreateMemory
          installations={view.installations.map((i) => ({ installationId: i.installationId, accountLogin: i.accountLogin, accountType: i.accountType, htmlUrl: i.htmlUrl, repositorySelection: i.repositorySelection }))}
          defaultName={`${view.workspace?.slug ?? "workspace"}-memory`}
          templateRepo={process.env.GITHUB_MEMORY_TEMPLATE_REPO ?? process.env.NEXT_PUBLIC_GITHUB_MEMORY_TEMPLATE_REPO}
          webUrl={githubWebUrl()}
          defaultOpen={view.installations.every((i) => i.repos.length === 0)}
        />
      </CardContent>
      <CardFooter className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">
          {enabledCount === 0 ? "Enable at least one repository to continue." : `${enabledCount} repositor${enabledCount === 1 ? "y" : "ies"} shared.`}
        </p>
        {enabledCount > 0 ? (
          <Link href="/onboarding?step=team" className={buttonVariants({ size: "lg" })}>
            Invite your team
            <ArrowRight />
          </Link>
        ) : (
          <span className={buttonVariants({ size: "lg", className: "pointer-events-none opacity-50" })} aria-disabled>
            Invite your team
            <ArrowRight />
          </span>
        )}
      </CardFooter>
    </Card>
  );
}

function TeamStep({ team, me }: { team: Team; me: string }) {
  const invitedSomeone = team.members.length + team.invitations.length > 1;
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Users className="size-5" />
          Invite your team
        </CardTitle>
        <CardDescription>
          Everyone you invite gets an email to join the workspace. They&apos;ll only see the files your <code>.permissions</code> rules open to
          them.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-6">
        <InviteForm />
        <div className="space-y-2">
          <h3 className="text-sm font-medium">In this workspace</h3>
          <TeamList team={team} admin me={me} />
        </div>
      </CardContent>
      <CardFooter className="flex flex-wrap justify-end gap-2">
        {!invitedSomeone && (
          <Link href="/onboarding?step=done" className={buttonVariants({ variant: "ghost", size: "lg" })}>
            Skip for now
          </Link>
        )}
        <Link href="/onboarding?step=done" className={buttonVariants({ size: "lg", variant: invitedSomeone ? "default" : "outline" })}>
          Finish
          <ArrowRight />
        </Link>
      </CardFooter>
    </Card>
  );
}

function DoneStep({ repos, workspace, gateway, invited }: { repos: string[]; workspace: string | null; gateway: string; invited: number }) {
  const first = repos[0];
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <PartyPopper className="size-5" />
          Your workspace is ready
        </CardTitle>
        <CardDescription>
          {repos.length} repositor{repos.length === 1 ? "y" : "ies"} shared
          {invited > 0 && `, ${invited} invitation${invited === 1 ? "" : "s"} pending`}. Here&apos;s how to clone a filtered view:
        </CardDescription>
      </CardHeader>
      {first && workspace && (
        <CardContent className="space-y-2">
          <p className="font-mono text-sm font-medium">{replicaName(workspace, first)}</p>
          {repoCommands(gateway, workspace, first).map((c) => (
            <CopyCommand key={c} command={c} />
          ))}
        </CardContent>
      )}
      <CardFooter className="flex flex-wrap justify-end gap-2">
        <Link href="/team" className={buttonVariants({ variant: "outline", size: "lg" })}>
          <Users />
          Manage team
        </Link>
        <Link href="/" className={buttonVariants({ size: "lg" })}>
          Go to dashboard
          <ArrowRight />
        </Link>
      </CardFooter>
    </Card>
  );
}
