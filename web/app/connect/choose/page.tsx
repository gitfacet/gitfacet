import { requireSession } from "@/lib/server/session";
import { ChooseInstallation } from "./choose";

export const dynamic = "force-dynamic";

// Choose the GitHub account to link (§4.3.5). The list comes from the signed gf_claim cookie,
// read by GET /api/github/claim: the page never receives a GitHub token.
export default async function ChoosePage() {
  await requireSession();
  return (
    <main className="mx-auto w-full max-w-xl space-y-6 px-4 py-10 sm:px-6">
      <div className="space-y-1">
        <h1 className="text-xl font-semibold tracking-tight">Choose the GitHub account</h1>
        <p className="text-sm text-muted-foreground">
          The GitFacet app is already installed on these accounts, which you administer. Choose the one to link to your active workspace.
        </p>
      </div>
      <ChooseInstallation />
    </main>
  );
}
