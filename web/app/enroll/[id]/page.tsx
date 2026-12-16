import Link from "next/link";
import { redirect } from "next/navigation";
import { AuthShell } from "@/components/auth/ui";
import { enrollmentStatus } from "@/lib/enrollment";
import { getEnrollment } from "@/lib/server/enrollment";
import { currentUser, listUserOrgIds, requireSession } from "@/lib/server/session";

export const dynamic = "force-dynamic";

/**
 * Link from a GitFacet enrollment email: it lets one person create an account and a workspace.
 * Signed-out visitors are sent to sign-in (proxy.ts), which offers account creation for this link.
 * The enrollment only works for the account whose email it was sent to: any other account gets the
 * same answer as for an unknown, expired or revoked one.
 */
export default async function EnrollPage({ params }: { params: Promise<{ id: string }> }) {
  const { userId } = await requireSession();
  const { id } = await params;
  const [user, enrollment] = await Promise.all([currentUser(), getEnrollment(id)]);
  const mine = !!enrollment && !!user && enrollment.email.toLowerCase() === user.email.toLowerCase();
  const status = mine ? enrollmentStatus(enrollment) : null;

  if (status === "pending") redirect("/onboarding?step=workspace");
  if (status === "used" && enrollment?.organizationId && (await listUserOrgIds(userId)).includes(enrollment.organizationId)) redirect("/");

  return (
    <AuthShell
      title="This invitation can't be used"
      subtitle={`It may have expired, been used or revoked, or it was sent to another address than ${user?.email ?? "yours"}. Ask the GitFacet team for a new one.`}
      footer={
        <Link href="/" className="font-medium text-foreground underline-offset-4 hover:underline">
          Go to GitFacet
        </Link>
      }
    >
      <span />
    </AuthShell>
  );
}
