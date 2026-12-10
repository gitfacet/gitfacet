import { headers } from "next/headers";
import { notFound } from "next/navigation";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { GeneralSettingsForm } from "@/components/settings/general-form";
import { gatewayUrl } from "@/lib/server/env";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/settings: the workspace's name and URL. */
export default async function GeneralSettingsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const { workspace: slug } = await params;
  const access = await workspaceAccess(slug);
  // The layout handles "switch"; it renders nothing below for it.
  if (access.kind !== "active") notFound();
  const { workspace, orgRole } = access;
  const admin = orgRole === "org:admin";
  const host = process.env.APP_URL ? new URL(process.env.APP_URL).host : ((await headers()).get("host") ?? "");

  return (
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
  );
}
