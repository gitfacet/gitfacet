"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Loader2, RefreshCw, Unlink } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const MESSAGES: Record<string, string> = {
  not_admin: "Action réservée aux administrateurs de l'organisation.",
  bad_origin: "Requête refusée (origine inattendue).",
  not_found: "Élément introuvable : rechargez la page.",
  github_unavailable: "GitHub ne répond pas. Réessayez dans un instant.",
};

async function call(url: string, method: string, body?: unknown): Promise<string | null> {
  try {
    const res = await fetch(url, {
      method,
      headers: body ? { "Content-Type": "application/json" } : undefined,
      body: body ? JSON.stringify(body) : undefined,
    });
    if (res.ok) return null;
    const data = (await res.json().catch(() => ({}))) as { error?: string };
    return MESSAGES[data.error ?? ""] ?? "L'opération a échoué. Réessayez.";
  } catch {
    return "Connexion impossible. Vérifiez votre réseau.";
  }
}

function useAction() {
  const router = useRouter();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [, startTransition] = useTransition();
  async function run(fn: () => Promise<string | null>) {
    setBusy(true);
    setError(null);
    const err = await fn();
    setBusy(false);
    if (err) setError(err);
    else startTransition(() => router.refresh());
  }
  return { busy, error, run };
}

export function InstallationActions({ installationId, account }: { installationId: number; account: string }) {
  const sync = useAction();
  const detach = useAction();
  const [confirming, setConfirming] = useState(false);
  return (
    <div className="flex flex-col items-start gap-2 sm:items-end">
      <div className="flex flex-wrap gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={sync.busy}
          onClick={() => sync.run(() => call(`/api/org/installations/${installationId}/sync`, "POST"))}
        >
          {sync.busy ? <Loader2 className="animate-spin" /> : <RefreshCw />}
          Synchroniser
        </Button>
        {!confirming ? (
          <Button variant="ghost" size="sm" onClick={() => setConfirming(true)}>
            <Unlink />
            Détacher
          </Button>
        ) : (
          <span className="flex items-center gap-2 text-xs">
            <span>Détacher {account} ?</span>
            <Button
              variant="destructive"
              size="sm"
              disabled={detach.busy}
              onClick={() => detach.run(() => call(`/api/org/installations/${installationId}`, "DELETE"))}
            >
              {detach.busy && <Loader2 className="animate-spin" />}
              Confirmer
            </Button>
            <Button variant="ghost" size="sm" onClick={() => setConfirming(false)}>
              Annuler
            </Button>
          </span>
        )}
      </div>
      {(sync.error || detach.error) && <p className="text-xs text-destructive">{sync.error ?? detach.error}</p>}
    </div>
  );
}

export function RepoToggle({ repoId, enabled, name }: { repoId: string; enabled: boolean; name: string }) {
  const action = useAction();
  const [value, setValue] = useState(enabled);
  return (
    <span className="flex flex-col items-end gap-1">
      <button
        type="button"
        role="switch"
        aria-checked={value}
        aria-label={`Exposer ${name} par GitFacet`}
        disabled={action.busy}
        onClick={() => {
          const next = !value;
          setValue(next);
          void action.run(async () => {
            const err = await call(`/api/org/repos/${repoId}`, "PATCH", { enabled: next });
            if (err) setValue(!next);
            return err;
          });
        }}
        className={cn(
          "relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-60",
          value ? "border-primary bg-primary" : "border-input bg-muted",
        )}
      >
        <span
          className={cn(
            "inline-block size-4 rounded-full bg-background shadow transition-transform",
            value ? "translate-x-4" : "translate-x-0.5",
          )}
        />
      </button>
      {action.error && <span className="text-xs text-destructive">{action.error}</span>}
    </span>
  );
}
