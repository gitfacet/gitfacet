import { notFound } from "next/navigation";
import { AssistantConnect } from "@/components/integrations/assistant-connect";
import { ActivateWorkspace } from "@/components/workspace/activate-workspace";
import { readerContext } from "@/lib/server/reader";

export const dynamic = "force-dynamic";

/** The workspace's AI assistant page, beside the repository's sidebar. */
export default async function RepositoryAssistantPage({ params }: { params: Promise<{ workspace: string; owner: string; repo: string }> }) {
  const p = await params;
  const ctx = await readerContext(p.workspace, p.owner, p.repo);
  if (ctx.kind === "switch") return <ActivateWorkspace orgId={ctx.orgId} name={ctx.name} />;
  if (ctx.kind === "none") notFound();
  return (
    <main className="mx-auto w-full max-w-4xl space-y-6 px-4 py-8 sm:px-6">
      <h1 className="text-2xl font-semibold tracking-tight">Connect your AI assistant</h1>
      <AssistantConnect workspace={ctx.workspace} />
    </main>
  );
}
