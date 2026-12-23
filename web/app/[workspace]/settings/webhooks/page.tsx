import { notFound } from "next/navigation";
import { WebhooksPanel } from "@/components/settings/webhooks-panel";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { pgPool } from "@/lib/server/db";
import { store } from "@/lib/server/store";
import { listWebhooks } from "@/lib/server/webhooks";
import { workspaceAccess } from "@/lib/server/workspace";
import { WEBHOOK_EVENTS } from "@/lib/webhooks";
import { repoPublicId } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

/** /<workspace>/settings/webhooks: outbound webhooks, for workspace admins. */
export default async function WebhookSettingsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const access = await workspaceAccess((await params).workspace);
  if (access.kind !== "active" || access.orgRole !== "org:admin") notFound();
  const { workspace } = access;
  const [webhooks, repos] = await Promise.all([listWebhooks(pgPool, workspace.id), store.listWorkspaceRepos(workspace.id)]);
  return (
    <Card>
      <CardHeader>
        <CardTitle>Webhooks</CardTitle>
        <CardDescription>
          GitFacet sends a signed HTTPS request when something happens in a repository. Each webhook acts as a service
          account: an event is sent only if that account, and the admin who last saved the webhook, can read every path
          it touched. Otherwise nothing is sent and nothing is shown here.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <WebhooksPanel initial={webhooks} events={[...WEBHOOK_EVENTS]} repos={repos.filter((r) => r.enabled).map((r) => ({ id: r.id, name: repoPublicId(workspace.slug, r) }))} />
      </CardContent>
    </Card>
  );
}
