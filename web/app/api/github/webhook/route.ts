// POST /api/github/webhook — événements de la GitHub App, authentifiés par signature HMAC (§4.3.7).
import { handleWebhook, MAX_WEBHOOK_BYTES } from "@/lib/github-webhook";
import { readLimited } from "@/lib/internal-api";
import { syncInstallation, tokens } from "@/lib/server/github-token";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  const raw = await readLimited(req, MAX_WEBHOOK_BYTES);
  if (!raw) return new Response(null, { status: 413 });
  try {
    const status = await handleWebhook(
      {
        raw,
        signature: req.headers.get("x-hub-signature-256"),
        delivery: req.headers.get("x-github-delivery"),
        event: req.headers.get("x-github-event"),
      },
      process.env.GITHUB_WEBHOOK_SECRET,
      {
        store,
        syncInstallation,
        forgetTokens: (id) => {
          try {
            tokens().forgetInstallation(id);
          } catch {
            /* fournisseur non configuré : aucun jeton en cache */
          }
        },
      },
    );
    return new Response(null, { status });
  } catch (err) {
    console.error("webhook: traitement en échec", (err as Error).message);
    return new Response(null, { status: 503 });
  }
}
