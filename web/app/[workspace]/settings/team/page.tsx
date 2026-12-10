import { notFound } from "next/navigation";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { InviteForm } from "@/components/team/invite-form";
import { TeamList } from "@/components/team/team-list";
import { teamClient } from "@/lib/server/clerk";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/settings/team: members and pending invitations; admins invite and revoke. */
export default async function TeamSettingsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const { workspace: slug } = await params;
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound();
  const { userId, orgId, orgRole } = access;
  const admin = orgRole === "org:admin";
  const tc = teamClient();
  const [members, invitations] = await Promise.all([tc.listMembers(orgId), tc.listInvitations(orgId)]);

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
    </>
  );
}
