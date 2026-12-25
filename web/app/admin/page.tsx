import type { Metadata } from "next";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { EnrollForm, EnrollmentActions, PendingAccounts } from "@/components/admin/enrollments";
import { enrollmentStatus, type EnrollmentStatus } from "@/lib/enrollment";
import { appUrl } from "@/lib/server/auth";
import { requirePlatformAdmin } from "@/lib/server/admin";
import { listEnrollments, listPendingAccounts, listWorkspaces } from "@/lib/server/enrollment";

export const dynamic = "force-dynamic";
export const metadata: Metadata = { title: "Admin · GitFacet" };

const STATUS: Record<EnrollmentStatus, { label: string; variant: "default" | "secondary" | "outline" | "destructive" }> = {
  pending: { label: "Pending", variant: "default" },
  used: { label: "Workspace created", variant: "secondary" },
  incomplete: { label: "Not completed", variant: "outline" },
  expired: { label: "Expired", variant: "outline" },
  revoked: { label: "Revoked", variant: "destructive" },
};

const date = (d: Date) => d.toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric" });

/**
 * GitFacet admin console: owners and admins of GitFacet's own workspace (GITFACET_ADMIN_ORG_ID)
 * only; everyone else gets a 404. Anyone may create an account; during the beta, an enrollment is
 * what lets one create a workspace. Approving an account that signed up on its own makes one.
 */
export default async function AdminPage() {
  await requirePlatformAdmin();
  const [pending, enrollments, workspaces] = await Promise.all([listPendingAccounts(), listEnrollments(), listWorkspaces()]);
  const now = new Date();
  const orgNames = new Map(workspaces.map((w) => [w.id, w.name]));

  return (
    <main className="mx-auto w-full max-w-5xl space-y-8 px-4 py-8 sm:px-6 sm:py-12">
      <div className="space-y-1">
        <p className="text-sm text-muted-foreground">GitFacet admin</p>
        <h1 className="text-2xl font-semibold tracking-tight">Clients and workspaces</h1>
      </div>

      <Card>
        <CardHeader>
          <CardTitle>Waiting for approval</CardTitle>
          <CardDescription>
            {pending.length === 0
              ? "No account is waiting."
              : "Accounts with a verified email, and no workspace, invitation or enrollment. Approving one emails them a link to create their workspace."}
          </CardDescription>
        </CardHeader>
        <CardContent>
          <PendingAccounts accounts={pending.map((a) => ({ id: a.id, email: a.email, name: a.name, signedUp: date(a.createdAt) }))} />
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Enroll a client</CardTitle>
          <CardDescription>
            They receive an email with a link to create their account and their organization&apos;s workspace. The link works once, for this
            email only, and expires after 14 days. Teammates then join through the workspace&apos;s own invitations.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <EnrollForm />
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Enrollments</CardTitle>
          <CardDescription>{enrollments.length === 0 ? "No client enrolled yet." : `${enrollments.length} most recent first.`}</CardDescription>
        </CardHeader>
        {enrollments.length > 0 && (
          <CardContent>
            <div className="overflow-x-auto">
              <table className="w-full text-sm">
                <thead className="text-left text-xs text-muted-foreground">
                  <tr className="border-b">
                    <th className="py-2 pr-3 font-medium">Email</th>
                    <th className="py-2 pr-3 font-medium">Status</th>
                    <th className="py-2 pr-3 font-medium">Note</th>
                    <th className="py-2 pr-3 font-medium">Invited</th>
                    <th className="py-2 font-medium">
                      <span className="sr-only">Actions</span>
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y">
                  {enrollments.map((e) => {
                    const status = enrollmentStatus(e, now);
                    return (
                      <tr key={e.id} className="align-top">
                        <td className="py-2.5 pr-3 font-medium break-all">{e.email}</td>
                        <td className="py-2.5 pr-3">
                          <Badge variant={STATUS[status].variant}>{STATUS[status].label}</Badge>
                          {status === "used" && e.organizationId && (
                            <p className="mt-1 text-xs text-muted-foreground">{orgNames.get(e.organizationId) ?? "Deleted workspace"}</p>
                          )}
                          {status === "pending" && <p className="mt-1 text-xs text-muted-foreground">Until {date(e.expiresAt)}</p>}
                          {status === "incomplete" && <p className="mt-1 text-xs text-muted-foreground">Workspace creation failed: resend to retry</p>}
                        </td>
                        <td className="max-w-56 py-2.5 pr-3 text-muted-foreground">{e.note || "—"}</td>
                        <td className="py-2.5 pr-3 whitespace-nowrap text-muted-foreground">
                          {date(e.createdAt)}
                          <p className="text-xs">by {e.invitedBy}</p>
                        </td>
                        <td className="py-2.5 text-right">
                          {(status === "pending" || status === "expired" || status === "incomplete") && (
                            <EnrollmentActions id={e.id} email={e.email} link={`${appUrl()}/enroll/${encodeURIComponent(e.id)}`} canCopy={status === "pending"} canRevoke={status !== "expired"} />
                          )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </CardContent>
        )}
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Workspaces</CardTitle>
          <CardDescription>{workspaces.length} in total.</CardDescription>
        </CardHeader>
        {workspaces.length > 0 && (
          <CardContent>
            <div className="overflow-x-auto">
              <table className="w-full text-sm">
                <thead className="text-left text-xs text-muted-foreground">
                  <tr className="border-b">
                    <th className="py-2 pr-3 font-medium">Name</th>
                    <th className="py-2 pr-3 font-medium">URL</th>
                    <th className="py-2 pr-3 font-medium">Owners</th>
                    <th className="py-2 pr-3 text-right font-medium">Members</th>
                    <th className="py-2 font-medium">Created</th>
                  </tr>
                </thead>
                <tbody className="divide-y">
                  {workspaces.map((w) => (
                    <tr key={w.id} className="align-top">
                      <td className="py-2.5 pr-3 font-medium">{w.name}</td>
                      <td className="py-2.5 pr-3 font-mono text-xs text-muted-foreground">{w.slug ? `/${w.slug}` : "—"}</td>
                      <td className="py-2.5 pr-3 break-all text-muted-foreground">{w.owners.join(", ") || "—"}</td>
                      <td className="py-2.5 pr-3 text-right tabular-nums">{w.members}</td>
                      <td className="py-2.5 whitespace-nowrap text-muted-foreground">{date(w.createdAt)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </CardContent>
        )}
      </Card>
    </main>
  );
}
