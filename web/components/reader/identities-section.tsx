import { IdCard } from "lucide-react";
import { PeopleEditor } from "@/components/reader/people-editor";
import { InviteForm } from "@/components/team/invite-form";
import { AddServiceAccount, ServiceAccountsPanel } from "@/components/team/service-accounts-panel";
import { repoCloneUrl } from "@/lib/commands";
import { IDENTITIES_PATH, USERS_PATH } from "@/lib/identities";
import { issuer } from "@/lib/issuer";
import { directoryPeople } from "@/lib/people";
import { gatewayUrl } from "@/lib/server/env";
import { teamDirectoryOf, type FacetSource } from "@/lib/server/reader";
import { currentSession, teamClient } from "@/lib/server/session";
import type { OkContext } from "@/lib/view-as";
import { repoPublicId, workspaceSettingsPath } from "@/lib/workspace-paths";

/**
 * The page at `.org/identities.yaml`, in either reader route: who the repository knows, and the GitFacet
 * account behind each name. `caller` is the signed-in person's own context, so it holds nothing they
 * can't read. Changes are offered to repository admins of this head only, never while they view the
 * repository as someone else; the server checks it again on every change.
 */
export async function IdentitiesSection({ caller, viewing, children }: {
  caller: OkContext<FacetSource>;
  /** Name of the person being viewed as, if any. */
  viewing: string | null;
  /** The file itself, shown folded under the editor. */
  children: React.ReactNode;
}) {
  const [session, dir] = await Promise.all([currentSession(), teamDirectoryOf(caller)]);
  if (!session?.orgId || dir.kind !== "ok") {
    return (
      <>
        <Header />
        <p className="mb-6 text-sm text-muted-foreground">The list couldn&apos;t be read right now. Try again in a moment.</p>
        {children}
      </>
    );
  }
  const team = teamClient();
  const [members, invitations] = await Promise.all([team.listMembers(session.orgId), team.listInvitations(session.orgId)]);
  const editable = dir.superAdmin && !viewing;
  const { people, candidates } = directoryPeople({ members, invitations }, dir.identities, issuer());
  const { record, workspace } = caller;
  const name = repoPublicId(workspace.slug, record);
  const repo = {
    id: record.id,
    name,
    takenNames: dir.identities.map((i) => i.name),
    ...(dir.newcomerSees !== undefined ? { newcomerSees: dir.newcomerSees } : {}),
  };
  // Joining the workspace is a workspace admin's call; /api/org/invitations checks it again.
  const inviter = editable && session.orgRole === "org:admin";

  return (
    <>
      <Header>
        {editable ? "Each change is one commit, reviewed before it's written." : "Only people with full access to this repository can change them."}
      </Header>
      {dir.legacy && editable && (
        <p className="mb-6 rounded-lg border border-dashed px-3 py-2 text-xs text-muted-foreground">
          This repository still uses <code>{USERS_PATH}</code>. Your first change renames it to <code>{IDENTITIES_PATH}</code> in the same commit.
        </p>
      )}
      <section id="people" className="mb-12 space-y-4">
        <div>
          <h2 className="text-xl font-semibold">People</h2>
          {editable && !inviter && (
            <p className="mt-1 text-sm text-muted-foreground">
              Someone needs a place in the workspace before you can add them here. A workspace admin can invite them.
            </p>
          )}
        </div>
        {inviter && (
          <details className="rounded-lg border">
            <summary className="cursor-pointer px-3 py-2.5 text-sm font-medium">Invite new members</summary>
            <div className="space-y-3 border-t p-3">
              <p className="text-sm text-muted-foreground">They join the workspace, then you review the commit that adds them to this repository.</p>
              <InviteForm repos={[repo]} preselect linksHref={workspaceSettingsPath(workspace.slug, "team")} />
            </div>
          </details>
        )}
        <PeopleEditor repo={repo} people={people} candidates={editable ? candidates : []} me={session.userId} myName={dir.me} editable={editable} />
      </section>
      <section id="service-accounts" className="mb-12 space-y-4">
        <div>
          <h2 className="text-xl font-semibold">Service accounts</h2>
          <p className="mt-1 text-sm text-muted-foreground">
            For a CI job or an agent that uses this repository without a person signing in. Each one signs in with its client ID and a client secret.
          </p>
        </div>
        {editable && <AddServiceAccount repo={{ id: record.id, name, me: dir.me, people: people.map((p) => p.name) }} />}
        <ServiceAccountsPanel
          repoId={record.id}
          repoName={name}
          accounts={dir.services}
          // An owner manages the secrets of their own account, but not while viewing as someone else.
          me={viewing ? null : dir.me}
          superAdmin={editable}
          cloneUrl={repoCloneUrl(gatewayUrl(), workspace.slug, record)}
        />
      </section>
      <details className="group">
        <summary className="cursor-pointer text-sm font-medium text-muted-foreground hover:text-foreground">Show the file</summary>
        <div className="mt-3">{children}</div>
      </details>
    </>
  );
}

function Header({ children }: { children?: React.ReactNode }) {
  return (
    <header className="mb-8">
      <div className="mb-4 flex size-[72px] items-center justify-center rounded-xl bg-muted/70">
        <IdCard className="size-9 text-foreground/70" />
      </div>
      <h1 className="text-[2.5rem] leading-[1.15] font-bold tracking-tight">People &amp; service accounts</h1>
      <p className="mt-3 max-w-2xl text-sm text-muted-foreground">
        Everyone this repository knows, and the GitFacet account behind each name. What they can open is set by each folder&apos;s permissions. {children}
      </p>
    </header>
  );
}
