import { notFound } from "next/navigation";
import { AssistantConnect } from "@/components/integrations/assistant-connect";
import { workspaceAccess } from "@/lib/server/workspace";

export const dynamic = "force-dynamic";

/** /<workspace>/integrations (AI assistant): how any member connects their own AI assistant to the workspace. */
export default async function IntegrationsPage({ params }: { params: Promise<{ workspace: string }> }) {
  const { workspace: slug } = await params;
  const access = await workspaceAccess(slug);
  if (access.kind !== "active") notFound(); // the layout switches workspace when needed
  return <AssistantConnect workspace={access.workspace} />;
}
