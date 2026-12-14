"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { ExternalLink } from "lucide-react";

export const inputClass =
  "block h-8 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30";

export async function post(url: string, body: unknown): Promise<{ ok: true; data: Record<string, unknown> } | { ok: false; message: string; error?: string }> {
  try {
    const res = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
    const data = (await res.json().catch(() => ({}))) as Record<string, unknown>;
    if (res.ok) return { ok: true, data };
    return { ok: false, error: String(data.error ?? ""), message: typeof data.message === "string" ? data.message : "That didn't work. Please try again." };
  } catch {
    return { ok: false, message: "Couldn't reach the server. Check your connection." };
  }
}

export const identitiesUrl = (repoId: string) => `/api/org/repos/${encodeURIComponent(repoId)}/identities`;

/** Changes to a repository's directory, one commit each. `busy` is the key of the change under way. */
export function useIdentityChanges() {
  const router = useRouter();
  const [, startTransition] = useTransition();
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [committed, setCommitted] = useState<{ commitSha: string; commitUrl: string } | null>(null);

  async function change(repoId: string, key: string, body: Record<string, unknown>): Promise<boolean> {
    setBusy(key);
    setError(null);
    setCommitted(null);
    const r = await post(identitiesUrl(repoId), body);
    setBusy(null);
    if (!r.ok) {
      setError(r.message);
      return false;
    }
    setCommitted({ commitSha: String(r.data.commitSha), commitUrl: String(r.data.commitUrl) });
    startTransition(() => router.refresh());
    return true;
  }

  /** For a change made elsewhere (the removal pop-up): shows its commit and reloads the page's data. */
  function landed(commit: { commitSha: string; commitUrl: string }) {
    setError(null);
    setCommitted(commit);
    startTransition(() => router.refresh());
  }

  const status = (
    <div aria-live="polite" className="space-y-2 text-sm">
      {error && <p className="text-destructive">{error}</p>}
      {committed && (
        <p className="text-emerald-700 dark:text-emerald-400">
          Committed and pushed{" "}
          <a href={committed.commitUrl} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 font-mono underline">
            {committed.commitSha.slice(0, 7)} <ExternalLink className="size-3" />
          </a>
        </p>
      )}
    </div>
  );
  return { busy, change, landed, status };
}
