"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";

type Account = { id: number; login: string; type: string };

export function ChooseInstallation() {
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<number | null>(null);

  useEffect(() => {
    fetch("/api/github/claim")
      .then(async (r) => (r.ok ? ((await r.json()) as { accounts: Account[] }).accounts : Promise.reject(r.status)))
      .then(setAccounts)
      .catch(() => setError("Ce choix a expiré. Recommencez la connexion depuis le tableau de bord."));
  }, []);

  async function choose(id: number) {
    setBusy(id);
    setError(null);
    try {
      const r = await fetch("/api/github/claim", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ installation_id: id }),
      });
      const data = (await r.json().catch(() => ({}))) as { redirect?: string; error?: string };
      if (r.ok && data.redirect?.startsWith("/")) {
        window.location.assign(data.redirect);
        return;
      }
      setError(
        data.error === "not_admin"
          ? "Vous n'administrez plus cette organisation."
          : data.error === "github_unavailable"
            ? "GitHub ne répond pas. Réessayez dans un instant."
            : "Ce compte ne peut pas être rattaché. Recommencez depuis le tableau de bord.",
      );
    } catch {
      setError("Connexion impossible. Vérifiez votre réseau.");
    }
    setBusy(null);
  }

  if (error && !accounts) {
    return (
      <div className="space-y-3">
        <p role="alert" className="text-sm text-destructive">{error}</p>
        <Link href="/" className="text-sm underline">Retour au tableau de bord</Link>
      </div>
    );
  }
  if (!accounts) {
    return (
      <p className="flex items-center gap-2 text-sm text-muted-foreground">
        <Loader2 className="size-4 animate-spin" /> Chargement…
      </p>
    );
  }
  return (
    <div className="space-y-3">
      <ul className="divide-y rounded-lg border">
        {accounts.map((a) => (
          <li key={a.id} className="flex items-center justify-between gap-3 px-3 py-3">
            <div className="min-w-0">
              <p className="truncate font-mono text-sm font-medium">{a.login}</p>
              <p className="text-xs text-muted-foreground">{a.type === "Organization" ? "Organisation GitHub" : "Compte personnel"}</p>
            </div>
            <Button size="sm" disabled={busy !== null} onClick={() => choose(a.id)}>
              {busy === a.id && <Loader2 className="animate-spin" />}
              Rattacher
            </Button>
          </li>
        ))}
      </ul>
      {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
    </div>
  );
}
