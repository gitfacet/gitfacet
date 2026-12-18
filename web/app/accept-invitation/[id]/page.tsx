import { AuthShell } from "@/components/auth/ui";
import { AcceptInvitation } from "@/components/workspace/accept-invitation";
import { auth } from "@/lib/server/auth";
import { query } from "@/lib/server/db";
import { requireSession } from "@/lib/server/session";
import { headers } from "next/headers";
import { authHeaders } from "@/lib/client-ip";

export const dynamic = "force-dynamic";

/**
 * Link from an invitation email. Signed-out visitors are sent to sign-in (proxy.ts), with a way to
 * create an account. The invitation is only shown to the account whose email it was sent to: any
 * other account gets the same answer as for an unknown or expired one.
 */
export default async function AcceptInvitationPage({ params }: { params: Promise<{ id: string }> }) {
  await requireSession();
  const { id } = await params;
  const session = await auth().api.getSession({ headers: authHeaders(await headers()) });
  const { rows } = await query<{ id: string; organizationId: string; name: string }>(
    `SELECT i.id, i."organizationId", o.name
       FROM "invitation" i JOIN "organization" o ON o.id = i."organizationId"
      WHERE i.id = $1 AND lower(i.email) = lower($2) AND i.status = 'pending' AND i."expiresAt" > now()`,
    [id, session?.user.email ?? ""],
  );
  const inv = rows[0];
  if (!inv)
    return (
      <AuthShell
        title="This invitation can't be used"
        subtitle={`It may have expired or been revoked, or it was sent to another address than ${session?.user.email ?? "yours"}. Ask an admin of the workspace for a new one.`}
      >
        <span />
      </AuthShell>
    );
  return <AcceptInvitation invitationId={inv.id} organizationId={inv.organizationId} organizationName={inv.name} />;
}
