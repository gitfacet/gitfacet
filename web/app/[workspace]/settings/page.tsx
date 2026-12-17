import { headers } from "next/headers";
import { notFound } from "next/navigation";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { buttonVariants } from "@/components/ui/button";
import { GeneralSettingsForm } from "@/components/settings/general-form";
import { gatewayUrl } from "@/lib/server/env";
import { store } from "@/lib/server/store";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/settings: the workspace's name and URL. */
export default async function GeneralSettingsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const { workspace: slug } = await params;
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound();

  const { workspace, orgRole } = access;
  const admin = orgRole === "org:admin";
  const host = process.env.APP_URL ? new URL(process.env.APP_URL).host : ((await headers()).get("host") ?? "");
  const installations = (await store.listInstallations(workspace.id)).filter((installation) => installation.status !== "deleted");
  const githubConfigured = [
    "GITHUB_APP_ID",
    "GITHUB_APP_SLUG",
    "GITHUB_APP_PRIVATE_KEY",
    "GITHUB_APP_CLIENT_ID",
    "GITHUB_APP_CLIENT_SECRET",
    "GITHUB_STATE_SECRET",
  ].every((key) => !!process.env[key]);

  return (
    <div className="space-y-6">
      <Card>
        <CardHeader>
          <CardTitle>General</CardTitle>
          <CardDescription>
            {admin ? "The workspace's name and the address of its pages and clone URLs." : "Only admins can change these settings."}
          </CardDescription>
        </CardHeader>
        <CardContent>
          <GeneralSettingsForm name={workspace.name} slug={workspace.slug} admin={admin} host={host} gateway={gatewayUrl()} />
        </CardContent>
      </Card>
      {admin && (
        <Card>
          <CardHeader>
            <CardTitle>GitHub integration (optional)</CardTitle>
            <CardDescription>Connect an existing GitHub organization as an optional backup origin.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3 text-sm">
            {githubConfigured ? (
              <a href="/api/github/install" className={buttonVariants({ variant: "outline", size: "sm" })}>
                Connect an existing GitHub organization
              </a>
            ) : (
              <p className="text-muted-foreground">GitHub integration is not configured on this server.</p>
            )}
            <p className="text-muted-foreground">
              {installations.length} GitHub account{installations.length === 1 ? "" : "s"} connected.
            </p>
          </CardContent>
        </Card>
      )}
    </div>
  );
}
