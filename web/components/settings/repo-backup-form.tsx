"use client";

import { useEffect, useState } from "react";
import { ExternalLink, Loader2, RefreshCw } from "lucide-react";
import { useRouter } from "next/navigation";
import { useAction } from "@/components/dashboard/actions";
import { Button, buttonVariants } from "@/components/ui/button";
import type { DestinationChoice } from "@/lib/backup-settings";
import { backupStatusText } from "@/lib/backup-status";
import type { BackupStatus } from "@/lib/backup-store";
import { cn } from "@/lib/utils";

const ERRORS: Record<string, string> = {
  not_admin: "Only workspace admins can manage backups.",
  bad_origin: "Request refused. Reload the page and try again.",
  restricted_files: "You can't read every file in this repository, so you can't export it.",
  destination_not_found: "GitFacet can't reach this repository on GitHub. Check that the GitFacet app has access to it.",
  destination_not_private: "This GitHub repository isn't private. Choose a private one.",
  destination_not_empty: "This GitHub repository already has commits. Create a new one without a README, license or .gitignore.",
  not_ready: "The repository must be served, and the GitHub account connected, before a backup can start.",
  already_configured: "This repository already has a backup. Reload the page.",
  in_use: "This GitHub repository is already used in GitFacet. Choose another one.",
};

async function send(repoId: string, method: string, body?: unknown): Promise<string | null> {
  try {
    const res = await fetch(`/api/org/repos/${repoId}/backup`, {
      method,
      headers: body ? { "Content-Type": "application/json" } : undefined,
      body: body ? JSON.stringify(body) : undefined,
    });
    if (res.ok) return null;
    const data = (await res.json().catch(() => ({}))) as { error?: string };
    return ERRORS[data.error ?? ""] ?? "That didn't work. Try again in a moment.";
  } catch {
    return "Couldn't reach the server. Check your connection.";
  }
}

/** The current backup: where it goes, how it is doing, retry and stop. */
export function BackupPanel({ backup, url }: { backup: BackupStatus; url: string }) {
  const retry = useAction();
  const stop = useAction();
  const [confirming, setConfirming] = useState(false);
  const router = useRouter();
  // Follows a copy until it ends.
  const pending = backup.active && (backup.running || backup.queued);
  useEffect(() => {
    if (!pending) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) router.refresh();
    }, 3_000);
    return () => window.clearInterval(timer);
  }, [pending, router]);
  return (
    <div className="space-y-4 text-sm">
      <div className="space-y-1">
        <a href={url} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 font-mono font-medium hover:underline">
          {backup.target} <ExternalLink className="size-3" />
        </a>
        <p role="status" className="flex items-center gap-1.5">
          {pending && <Loader2 className="size-3.5 animate-spin" />}
          {backupStatusText(backup)}
        </p>
        <p className="text-muted-foreground">Last successful check: {backup.lastSuccessAt ? new Date(backup.lastSuccessAt).toUTCString() : "None yet"}</p>
      </div>
      {confirming ? (
        <div className="space-y-3 rounded-lg border p-3">
          <p>Stop copying to this repository? What GitHub already has stays there, and GitFacet never serves that copy. To back up again, you&apos;ll need a new empty repository.</p>
          <div className="flex gap-2">
            <Button variant="destructive" size="sm" disabled={stop.busy} onClick={() => stop.run(() => send(backup.repoId, "DELETE"))}>Stop backup</Button>
            <Button variant="ghost" size="sm" disabled={stop.busy} onClick={() => setConfirming(false)}>Cancel</Button>
          </div>
        </div>
      ) : (
        <div className="flex gap-2">
          <Button variant="outline" size="sm" disabled={retry.busy || !backup.active || backup.running || backup.queued}
            onClick={() => retry.run(() => send(backup.repoId, "POST"))}>
            <RefreshCw />
            Check again
          </Button>
          <Button variant="ghost" size="sm" onClick={() => setConfirming(true)}>Stop backup</Button>
        </div>
      )}
      {(retry.error ?? stop.error) && <p role="alert" className="text-destructive">{retry.error ?? stop.error}</p>}
    </div>
  );
}

/** Choosing an empty private GitHub repository as the destination. */
export function BackupSetup({ repoId, choices, incomplete, createUrl }: {
  repoId: string;
  choices: DestinationChoice[];
  incomplete: boolean;
  createUrl: string;
}) {
  const router = useRouter();
  const action = useAction();
  const [target, setTarget] = useState("");
  const [accepted, setAccepted] = useState(false);
  const choice = choices.find((c) => String(c.repoId) === target);
  return (
    <form
      className="space-y-5 text-sm"
      onSubmit={(event) => {
        event.preventDefault();
        if (!choice || !accepted) return;
        void action.run(() => send(repoId, "PUT", { installation_id: choice.installationId, repo_id: choice.repoId, accept_full_copy: true }));
      }}
    >
      <div className="space-y-2">
        <h3 className="font-medium">1. Create an empty private repository</h3>
        <p className="text-muted-foreground">
          Don&apos;t add a README, license or .gitignore. If the GitFacet app only has access to selected repositories, add the new one to it on GitHub.
        </p>
        <a href={createUrl} target="_blank" rel="noreferrer" className={cn(buttonVariants({ variant: "outline", size: "sm" }))}>
          Create on GitHub <ExternalLink />
        </a>
      </div>
      <div className="space-y-2">
        <h3 className="font-medium" id="backup-destination">2. Choose it here</h3>
        <div className="flex flex-wrap gap-2">
          <select
            aria-labelledby="backup-destination"
            className="h-9 min-w-0 flex-1 rounded-lg border bg-background px-3"
            required
            value={choice ? target : ""}
            onChange={(event) => setTarget(event.target.value)}
          >
            <option value="" disabled>{choices.length ? "Select a repository" : "No empty private repository found"}</option>
            {choices.map((c) => <option key={c.repoId} value={c.repoId}>{c.name}</option>)}
          </select>
          <Button type="button" variant="outline" size="lg" onClick={() => router.refresh()}><RefreshCw /> Refresh list</Button>
        </div>
        {incomplete && <p className="text-destructive">Some connected GitHub accounts didn&apos;t answer. Refresh the list in a moment.</p>}
      </div>
      <label className="flex items-start gap-2">
        <input type="checkbox" className="mt-0.5 size-4" checked={accepted} onChange={(event) => setAccepted(event.target.checked)} />
        <span>
          I understand that everyone who can read this GitHub repository will see every file, including restricted folders and the full history of main.
        </span>
      </label>
      <Button type="submit" disabled={!choice || !accepted || action.busy}>
        {action.busy && <Loader2 className="animate-spin" />}
        Start backup
      </Button>
      {action.error && <p role="alert" className="text-destructive">{action.error}</p>}
    </form>
  );
}
