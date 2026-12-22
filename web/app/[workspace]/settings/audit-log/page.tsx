import { notFound } from "next/navigation";
import { AuditLogView } from "@/components/settings/audit-log-view";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { AUDIT_PAGE_DEFAULT } from "@/lib/audit-log";
import { listAuditEvents } from "@/lib/server/audit-log";
import { pgPool } from "@/lib/server/db";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/settings/audit-log: security events, for workspace admins. */
export default async function AuditLogPage({ params }: { params: Promise<{ workspace: string }> }) {
  const access = await workspaceAccess((await params).workspace);
  if (access.kind !== "active" || access.orgRole !== "org:admin") notFound();
  const page = await listAuditEvents(pgPool, access.workspace.id, { limit: AUDIT_PAGE_DEFAULT });
  return (
    <Card>
      <CardHeader>
        <CardTitle>Audit log</CardTitle>
        <CardDescription>
          Changes to members, invitations, CI runners, merge protections and webhooks. Entries can be added, never edited or deleted.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <AuditLogView initial={page.events} initialCursor={page.nextCursor} />
      </CardContent>
    </Card>
  );
}
