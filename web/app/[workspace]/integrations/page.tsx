import { headers } from "next/headers";
import { notFound } from "next/navigation";
import { BookOpen, Eye, Lock, Unplug } from "lucide-react";
import { AssistantTabs } from "@/components/integrations/assistant-tabs";
import { CopyCommand } from "@/components/dashboard/copy-command";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { mcpResource, protectedResourceUrl } from "@/lib/mcp";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** The request as the connector routes see it, for the same public origin (APP_URL, else the host). */
async function requestLike(): Promise<Request> {
  const h = await headers();
  const host = h.get("x-forwarded-host") ?? h.get("host") ?? "localhost";
  const proto = h.get("x-forwarded-proto") ?? (host.startsWith("localhost") || host.startsWith("127.") ? "http" : "https");
  return new Request(`${proto}://${host}/`);
}

/** /<workspace>/integrations (AI assistant): how any member connects their own AI assistant to the workspace. */
export default async function IntegrationsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const { workspace: slug } = await params;
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound(); // the layout switches workspace when needed
  const { workspace } = access;
  const request = await requestLike();

  return (
    <>
      <p className="text-sm text-muted-foreground">
        Connect Claude, ChatGPT or another assistant to {workspace.name}&apos;s documents, then ask questions in your own words. You sign in as yourself.
      </p>

      <Card>
        <CardHeader>
          <CardTitle>Your connector address</CardTitle>
          <CardDescription>Paste it in your assistant when it asks for a server or connector URL.</CardDescription>
        </CardHeader>
        <CardContent>
          <CopyCommand command={mcpResource(request, workspace.slug)} />
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Add it to your assistant</CardTitle>
        </CardHeader>
        <CardContent>
          <AssistantTabs url={mcpResource(request, workspace.slug)} metadataUrl={protectedResourceUrl(request, workspace.slug)} />
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>What your assistant can see</CardTitle>
        </CardHeader>
        <CardContent>
          <ul className="space-y-3 text-sm">
            <li className="flex gap-3">
              <Eye className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
              <span>Exactly the documents you can read in GitFacet, nothing more. Pages hidden from you stay hidden from your assistant.</span>
            </li>
            <li className="flex gap-3">
              <BookOpen className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
              <span>The latest version of each document. It doesn&apos;t see past versions or who changed what.</span>
            </li>
            <li className="flex gap-3">
              <Lock className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
              <span>It can&apos;t change your documents. It can only open, comment on, review, close or merge pull requests if you allow that when you connect it.</span>
            </li>
            <li className="flex gap-3">
              <Unplug className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
              <span>
                To disconnect, remove or disconnect GitFacet in your assistant&apos;s connector settings. If you leave the workspace, the connection stops working at once.
              </span>
            </li>
          </ul>
        </CardContent>
      </Card>
    </>
  );
}
