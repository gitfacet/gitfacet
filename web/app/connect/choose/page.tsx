import { auth } from "@clerk/nextjs/server";
import { ChooseInstallation } from "./choose";

export const dynamic = "force-dynamic";

// Choix du compte GitHub à rattacher (§4.3.5). La liste vient du cookie signé gf_claim,
// lu par GET /api/github/claim : la page ne reçoit aucun jeton GitHub.
export default async function ChoosePage() {
  await auth.protect();
  return (
    <main className="mx-auto w-full max-w-xl space-y-6 px-4 py-10 sm:px-6">
      <div className="space-y-1">
        <h1 className="text-xl font-semibold tracking-tight">Choisir le compte GitHub</h1>
        <p className="text-sm text-muted-foreground">
          L&apos;application GitFacet est déjà installée sur ces comptes, que vous administrez. Choisissez celui à rattacher à
          l&apos;organisation active.
        </p>
      </div>
      <ChooseInstallation />
    </main>
  );
}
