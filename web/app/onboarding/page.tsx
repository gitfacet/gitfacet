import Link from "next/link";
import { redirect } from "next/navigation";
import { requireSession } from "@/lib/server/session";
import { ArrowRight, FolderGit2, PartyPopper, Users } from "lucide-react";
import { buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from "@/components/ui/card";
import { flashFrom } from "@/components/dashboard/dashboard-view";
import { ConnectRepo } from "@/components/onboarding/connect-repo";
import { Stepper } from "@/components/onboarding/stepper";
import { WaitingForApproval } from "@/components/onboarding/waiting-for-approval";
import { CreateWorkspace } from "@/components/workspace/create-workspace";
import { InviteForm } from "@/components/team/invite-form";
import { TeamList } from "@/components/team/team-list";
import { ProvisionWorkspace } from "@/components/onboarding/provision-workspace";
import { repoConnectPlan } from "@/lib/commands";
import { isManagedRepoSlug, managedRepoPath, replicaPath } from "@/lib/workspace-paths";
import { DEFAULT_MANAGED_REPO_SLUG } from "@/lib/managed-provisioning";
import { onboarding } from "@/lib/onboarding";
import { loadOrgView, type OrgView } from "@/lib/org";
import type { Team } from "@/lib/team";
import { currentUser, getOrg, listUserOrgIds, teamClient } from "@/lib/server/session";
import { canCreateWorkspace } from "@/lib/server/admin";
import { appUrl } from "@/lib/server/auth";
import { gatewayUrl } from "@/lib/server/env";
import { listReceivedInvitations } from "@/lib/server/received-invitations";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

type Search = { step?: string; setup?: string; connected?: string; github?: string; github_error?: string; repo?: string | string[] };

export default async function OnboardingPage({ searchParams }: { searchParams: Promise<Search> }) {
  const params = await searchParams;
  const { userId, orgId, orgRole } = await requireSession();
  // Invited members have nothing to set up and go straight to the dashboard
  // (with a GitFacet enrollment, they may still create a workspace of their own).
  if (orgId && orgRole !== "org:admin" && params.step !== "workspace") redirect("/");

  let view: OrgView = { workspace: null, installations: [], managedRepos: [] };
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
    if (!hasOtherOrgs && !(await canCreateWorkspace())) return <Waiting />;
  }

  const repos = view.installations.flatMap((i) => i.repos);
  const enabled = repos.filter((r) => r.enabled);
  const hasReadyRepo = view.managedRepos.some((r) => r.provisioningState === "ready" && r.enabled) || enabled.length > 0;
  const { current, steps } = onboarding(
    { hasOrg: !!orgId, hasReadyRepo, teamSize: team.members.length + team.invitations.length },
    params.step,
  );
  const flash = flashFrom(params);

  return (
    <main className="mx-auto w-full max-w-3xl space-y-8 px-4 py-8 sm:px-6 sm:py-12">
      <div className="space-y-1">
        <p className="text-sm text-muted-foreground">Getting started{orgName && ` · ${orgName}`}</p>
        <h1 className="text-2xl font-semibold tracking-tight">Your repository, filtered for everyone on your team</h1>
        <p className="text-sm text-muted-foreground">
          Need help organizing your first folders?{" "}
          <Link href="/guides" className="underline underline-offset-4">See setup and migration guides</Link>.
        </p>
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

      {current === "workspace" && <WorkspaceStep showExisting={!orgId && hasOtherOrgs} canCreate={await canCreateWorkspace()} gateway={gatewayUrl()} />}
      {current === "team" && <TeamStep team={team} me={userId} />}
      {current === "done" && (
        <DoneStep
          managed={view.managedRepos[0]}
          requestedRepo={typeof params.repo === "string" && isManagedRepoSlug(params.repo) ? params.repo : undefined}
          fallback={enabled[0]}
          workspace={view.workspace?.slug ?? null}
          gateway={gatewayUrl()}
          appOrigin={appUrl()}
          invited={team.invitations.length}
        />
      )}
    </main>
  );
}

/** No workspace, and none to create yet: there is no step to show. */
async function Waiting() {
  const user = await currentUser();
  if (!user) redirect("/sign-in");
  const invitations = user.emailVerified ? await listReceivedInvitations(user.email) : [];
  return (
    <main className="mx-auto w-full max-w-xl space-y-8 px-4 py-8 sm:px-6 sm:py-12">
      <h1 className="text-2xl font-semibold tracking-tight">Welcome to GitFacet</h1>
      <WaitingForApproval email={user.email} emailVerified={user.emailVerified} invitations={invitations.map((i) => ({ id: i.id, workspaceName: i.workspaceName }))} />
    </main>
  );
}

function WorkspaceStep({ showExisting, canCreate, gateway }: { showExisting: boolean; canCreate: boolean; gateway: string }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle>{canCreate ? "Create your team\u2019s workspace" : "Workspaces are invite-only during the beta"}</CardTitle>
        <CardDescription>
          {canCreate ? (
            "A workspace groups your private GitFacet repository and the people who can access it. Name it after your team or company."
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
        <CreateWorkspace showExisting={showExisting} canCreate={canCreate} gateway={gateway} />
      </CardContent>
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

function DoneStep({
  managed,
  requestedRepo,
  fallback,
  workspace,
  gateway,
  appOrigin,
  invited,
}: {
  managed?: OrgView["managedRepos"][number];
  requestedRepo?: string;
  fallback?: OrgView["installations"][number]["repos"][number];
  workspace: string | null;
  gateway: string;
  appOrigin: string;
  invited: number;
}) {
  const ready = managed ? managed.provisioningState === "ready" && managed.enabled : !!fallback?.enabled;
  const first = managed ?? fallback;
  const plan = first && workspace && ready ? repoConnectPlan({ gateway, workspaceSlug: workspace, repo: first, appOrigin }) : null;
  const repoHref = first && workspace ? (managed ? managedRepoPath(workspace, managed.repoSlug) : replicaPath(workspace, fallback!.githubRepo)) : null;
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <PartyPopper className="size-5" />
          Connect your repository
        </CardTitle>
        <CardDescription>
          {plan ? (
            <>
              Repository <span className="font-mono text-foreground">{plan.repoName}</span> is ready
              {invited > 0 && ` (${invited} invitation${invited === 1 ? "" : "s"} pending)`}. Install the{" "}
              <code className="font-mono">gfct</code> CLI and sign in so standard Git commands work — manually in your terminal, or by
              giving the setup prompt to your AI coding agent.
            </>
          ) : (
            <>
              {first ? "Your repository is being prepared" : "Your workspace is ready"}
              {invited > 0 && `, ${invited} invitation${invited === 1 ? "" : "s"} pending`}.
            </>
          )}
        </CardDescription>
      </CardHeader>
      {!ready && workspace && (
        <CardContent>
          <ProvisionWorkspace
            workspaceSlug={workspace}
            repoSlug={managed?.repoSlug ?? requestedRepo ?? DEFAULT_MANAGED_REPO_SLUG}
            initialState={managed?.provisioningState ?? "missing"}
            initialError={managed?.provisioningError ?? null}
          />
        </CardContent>
      )}
      {plan && (
        <CardContent>
          <ConnectRepo plan={plan} />
        </CardContent>
      )}
      <CardFooter className="flex flex-wrap justify-end gap-2">
        {plan && repoHref && (
          <Link href={repoHref} className={buttonVariants({ variant: "outline", size: "lg" })}>
            <FolderGit2 />
            Open repository
          </Link>
        )}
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
