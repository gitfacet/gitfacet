"use client";

import { useEffect, useState } from "react";
import { CommitDialog } from "@/components/commit-dialog";
import { Input } from "@/components/ui/input";
import type { FileDiff } from "@/lib/line-diff";
import { validateDirectoryUsername } from "@/lib/onboarding-bootstrap";

export type Bootstrap = {
  status: string;
  githubLogin: string | null;
  branch: string;
  memberName: string;
  canDirectCommit: boolean;
  diff?: FileDiff[];
  commitMessage?: string;
  /** Sent back with the commit: only what this preview describes is written. */
  digest?: string;
  error?: string;
};

/** The person proved their GitHub access, and the app can commit for them. */
export const canReview = (b: Bootstrap) => b.canDirectCommit && !!b.githubLogin;

export async function inspectAccess(repoId: string, username?: string): Promise<{ data: Bootstrap } | { message: string }> {
  const query = username === undefined ? "" : `?username=${encodeURIComponent(username)}`;
  const response = await fetch(`/api/org/repos/${repoId}/bootstrap${query}`, { cache: "no-store" }).catch(() => null);
  const body = (await response?.json().catch(() => null)) as (Partial<Bootstrap> & { message?: string }) | null;
  return response?.ok && body?.status && body.branch ? { data: body as Bootstrap } : { message: body?.message ?? "Could not inspect repository." };
}

type Props = {
  repoId: string;
  repoName: string;
  initial: Bootstrap;
  onClose: () => void;
  onCommitted: () => void;
  /** The commit can't be made from here any more: expired check, protected branch, no write access. */
  onRefused: (error: string, message: string) => void;
};

/** Adds the signed-in person to a repository: shows the commit as a Git diff, then makes it. */
export function AccessDialog({ repoId, repoName, initial, onClose, onCommitted, onRefused }: Props) {
  const [data, setData] = useState(initial);
  const [name, setName] = useState(initial.memberName);
  // The name the diff on screen is for: nothing else can be committed.
  const [shown, setShown] = useState(initial.memberName);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const nameError = validateDirectoryUsername(name);
  const files = data.diff ?? [];

  useEffect(() => {
    if (name === shown || validateDirectoryUsername(name)) return;
    let stale = false;
    const timer = window.setTimeout(async () => {
      const r = await inspectAccess(repoId, name);
      if (stale) return;
      if ("message" in r) return setError(r.message);
      if (!canReview(r.data)) return onRefused("unverified", "Verify your GitHub access again to continue.");
      setError(null);
      setData(r.data);
      setShown(name);
    }, 350);
    return () => {
      stale = true;
      window.clearTimeout(timer);
    };
  }, [name, shown, repoId, onRefused]);

  async function commit() {
    setBusy(true);
    setError(null);
    const response = await fetch(`/api/org/repos/${repoId}/bootstrap`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ confirm: true, join: data.status === "needs_member", username: shown, digest: data.digest }),
    }).catch(() => null);
    if (response?.ok) return onCommitted();
    const body = (await response?.json().catch(() => null)) as { message?: string; error?: string } | null;
    const message = body?.message ?? "GitHub refused the commit.";
    // The repository changed meanwhile: show the new diff, nothing was written.
    if (body?.error === "forbidden" || body?.error === "changed") {
      const r = await inspectAccess(repoId, shown);
      if ("data" in r && canReview(r.data)) {
        setData(r.data);
        setError("The repository changed since you opened this. Review the new changes, then commit again.");
        return setBusy(false);
      }
      return onRefused(body.error, message);
    }
    if (body?.error === "unverified" || body?.error === "protected" || body?.error === "no_write") return onRefused(body.error, message);
    setError(message);
    setBusy(false);
  }

  return (
    <CommitDialog
      title={
        <>
          Add yourself to <span className="font-mono">{repoName}</span>
        </>
      }
      branch={data.branch}
      preview={{ files, message: data.commitMessage ?? "" }}
      summary={data.status === "empty_repo" ? `${files.length} commits, one per file (the repository is empty)` : undefined}
      stale={name !== shown}
      error={nameError ?? error ?? data.error ?? null}
      busy={busy}
      note={
        <>
          GitHub access verified as <span className="font-mono">{data.githubLogin}</span>
        </>
      }
      onCommit={() => void commit()}
      onClose={onClose}
    >
      <label className="block space-y-1">
        <span className="text-xs text-muted-foreground">Your name in this repository</span>
        <Input value={name} onChange={(e) => setName(e.target.value.toLowerCase())} className="font-mono" />
      </label>
    </CommitDialog>
  );
}
