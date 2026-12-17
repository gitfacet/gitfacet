"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { ExternalLink } from "lucide-react";
import type { Commit } from "@/components/commit-dialog";

export const inputClass =
  "block h-8 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30";

export const identitiesUrl = (repoId: string) => `/api/org/repos/${encodeURIComponent(repoId)}/identities`;

/** After a commit made in the pop-up (components/commit-dialog.tsx): links to it and reloads the page's data. */
export function useLanded() {
  const router = useRouter();
  const [, startTransition] = useTransition();
  const [committed, setCommitted] = useState<Commit | null>(null);

  function landed(commit: Commit) {
    setCommitted(commit);
    startTransition(() => router.refresh());
  }

  const status = (
    <div aria-live="polite" className="text-sm">
      {committed && (
        <p className="text-emerald-700 dark:text-emerald-400">
          Committed and pushed{" "}
          {committed.commitUrl ? <a href={committed.commitUrl} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 font-mono underline">{committed.commitSha.slice(0, 7)} <ExternalLink className="size-3" /></a> : <span className="font-mono">{committed.commitSha.slice(0, 7)}</span>}
        </p>
      )}
    </div>
  );
  return { landed, status };
}
