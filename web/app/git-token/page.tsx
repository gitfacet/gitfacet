// Jeton Git : un jeton d'identité OpenID Connect émis par Clerk (JWT template), que la
// passerelle vérifie avec la découverte OIDC et les clés publiques de Clerk.
// Il se colle comme mot de passe à `git clone` et expire au bout d'une heure au plus.
import { auth } from "@clerk/nextjs/server";
import { REPO } from "@/lib/github";

export const dynamic = "force-dynamic";

function decodePayload(jwt: string): { exp?: number; email?: string } {
  try {
    return JSON.parse(Buffer.from(jwt.split(".")[1], "base64url").toString("utf8"));
  } catch {
    return {};
  }
}

export default async function GitTokenPage() {
  const { getToken } = await auth.protect();
  const template = process.env.CLERK_GIT_JWT_TEMPLATE ?? "git-acl";
  const gateway = (process.env.GITACL_PUBLIC_URL ?? "").replace(/\/$/, "");

  let token: string | null = null;
  let error: string | null = null;
  try {
    token = await getToken({ template });
  } catch (e) {
    error = (e as Error).message;
  }

  if (!token) {
    return (
      <main className="mx-auto mt-[10vh] max-w-2xl space-y-2 p-8">
        <h1 className="text-xl font-semibold">Jeton Git indisponible</h1>
        <p className="text-muted-foreground">
          Clerk n&apos;a pas délivré de jeton pour le modèle JWT « {template} ». Vérifiez qu&apos;il existe dans le
          tableau de bord Clerk (JWT templates).
        </p>
        {error && <pre className="text-xs text-muted-foreground">{error}</pre>}
      </main>
    );
  }

  const { exp, email } = decodePayload(token);
  const login = email?.split("@")[0];
  const expires = exp ? new Date(exp * 1000).toLocaleTimeString("fr-FR") : "?";
  const clone = `git clone ${gateway || "https://<passerelle>"}/${REPO.owner}/${REPO.name}.git`;

  return (
    <main className="mx-auto mt-[8vh] max-w-2xl space-y-6 p-8">
      <div className="space-y-1">
        <h1 className="text-xl font-semibold">Jeton Git</h1>
        <p className="text-muted-foreground">
          Identifiant <span className="font-mono text-foreground">{login ?? "?"}</span> · expire à {expires}
        </p>
      </div>
      <section className="space-y-2">
        <h2 className="text-sm font-medium">1. Cloner</h2>
        <pre className="overflow-x-auto rounded-md border bg-muted p-3 text-xs">{clone}</pre>
      </section>
      <section className="space-y-2">
        <h2 className="text-sm font-medium">2. Coller ce jeton comme mot de passe</h2>
        <textarea
          readOnly
          value={token}
          rows={6}
          className="w-full break-all rounded-md border bg-muted p-3 font-mono text-xs"
        />
        <p className="text-xs text-muted-foreground">
          Le nom d&apos;utilisateur est ignoré. Après expiration, revenez sur cette page pour un nouveau jeton.
        </p>
      </section>
    </main>
  );
}
