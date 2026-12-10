import { auth } from "@clerk/nextjs/server";
import { redirect } from "next/navigation";
import { Users } from "lucide-react";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { InviteForm } from "@/components/team/invite-form";
import { TeamList } from "@/components/team/team-list";
import { getOrg, teamClient } from "@/lib/server/clerk";

export const dynamic = "force-dynamic";

export default async function TeamPage() {
  const { userId, orgId, orgRole } = await auth.protect();
  if (!orgId) redirect("/onboarding");
  const admin = orgRole === "org:admin";
  const tc = teamClient();
  const [members, invitations, org] = await Promise.all([tc.listMembers(orgId), tc.listInvitations(orgId), getOrg(orgId)]);

  return (
    <main className="mx-auto w-full max-w-3xl space-y-6 px-4 py-8 sm:px-6">
      <div className="space-y-1">
        <p className="text-sm text-muted-foreground">{org.name}</p>
        <h1 className="flex items-center gap-2 text-2xl font-semibold tracking-tight">
          <Users className="size-6" />
          Team
        </h1>
      </div>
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
    </main>
  );
}
