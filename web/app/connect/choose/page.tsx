import { requireSession } from "@/lib/server/session";
import { ChooseInstallation } from "./choose";

export const dynamic = "force-dynamic";

// Choose the GitHub account to link (§4.3.5). The list comes from the signed gf_claim cookie,
// read by GET /api/github/claim: the page never receives a GitHub token.
export default async function ChoosePage({ searchParams }: { searchParams: Promise<{ github_error?: string }> }) {
  await requireSession();
  const { github_error } = await searchParams;
  return (
    <main className="mx-auto w-full max-w-xl space-y-6 px-4 py-10 sm:px-6">
      <div className="space-y-1">
        <h1 className="text-xl font-semibold tracking-tight">Choose the GitHub account</h1>
        <p className="text-sm text-muted-foreground">
          The GitFacet app is already installed on these accounts, which you administer. Choose the one to link to your active workspace.
        </p>
      </div>
      {github_error === "app_permissions" && (
        <p role="status" className="rounded-lg border bg-muted px-4 py-3 text-sm">
          Some GitHub organizations aren&apos;t listed: GitHub didn&apos;t let GitFacet check that you administer them, because the GitFacet app
          is missing the &quot;Members: read&quot; permission there or the organization hasn&apos;t accepted it yet. An organization owner can
          accept it under the organization&apos;s Settings &gt; GitHub Apps.
        </p>
      )}
      <ChooseInstallation />
    </main>
  );
}
