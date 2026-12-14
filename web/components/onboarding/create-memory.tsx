"use client";

import { useState } from "react";
import { ExternalLink, Plus } from "lucide-react";
import { SyncButton } from "@/components/dashboard/actions";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { buildCreateRepoUrl, validateNewRepoName } from "@/lib/onboarding-bootstrap";

type Installation = { installationId: number; accountLogin: string; accountType: string; htmlUrl: string; repositorySelection: "all" | "selected" };

/** Starts a new, empty repository: GitHub creates it, then it shows up in the list like any other. */
export function CreateMemory({ installations, defaultName, templateRepo, webUrl, defaultOpen }: { installations: Installation[]; defaultName: string; templateRepo?: string; webUrl: string; defaultOpen: boolean }) {
  const [open, setOpen] = useState(defaultOpen);
  const [installationId, setInstallationId] = useState(installations[0]?.installationId ?? 0);
  const [name, setName] = useState(defaultName);
  const [isPrivate, setIsPrivate] = useState(true);
  const account = installations.find((i) => i.installationId === installationId);
  const check = validateNewRepoName(name);

  if (!open)
    return (
      <Button variant="outline" size="sm" onClick={() => setOpen(true)}>
        <Plus />
        Create a new repository
      </Button>
    );

  const create = () => {
    if (!account || !check.ok) return;
    window.open(
      buildCreateRepoUrl({ webUrl, accountLogin: account.accountLogin, accountType: account.accountType, repoName: check.name, templateRepo, visibility: isPrivate ? "private" : "public" }),
      "_blank",
      "noopener,noreferrer",
    );
  };

  return (
    <section className="space-y-3 rounded-lg border p-4 text-sm">
      <div className="flex items-center justify-between gap-2">
        <h3 className="font-medium">Create a new repository</h3>
        <Button variant="ghost" size="sm" onClick={() => setOpen(false)}>
          Close
        </Button>
      </div>
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="space-y-1">
          <span className="text-xs text-muted-foreground">GitHub account</span>
          <select className="block h-8 w-full rounded-lg border bg-background px-2" value={installationId} onChange={(e) => setInstallationId(Number(e.target.value))}>
            {installations.map((i) => (
              <option key={i.installationId} value={i.installationId}>
                {i.accountLogin}
              </option>
            ))}
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-xs text-muted-foreground">Repository name</span>
          <Input value={name} onChange={(e) => setName(e.target.value)} />
        </label>
      </div>
      {!check.ok && <p className="text-destructive">{check.error}</p>}
      <label className="flex items-center gap-2">
        <input type="checkbox" checked={isPrivate} onChange={(e) => setIsPrivate(e.target.checked)} /> Private repository
      </label>
      <ol className="list-decimal space-y-2 pl-5">
        <li>
          <Button size="sm" disabled={!account || !check.ok} onClick={create}>
            Create it on GitHub <ExternalLink />
          </Button>
        </li>
        {account?.repositorySelection === "selected" && (
          <li>
            <a className="underline" href={account.htmlUrl} target="_blank" rel="noreferrer">
              Give GitFacet access to it
            </a>{" "}
            on GitHub.
          </li>
        )}
        <li className="space-x-2">
          <span>Come back and refresh the list, then set up your access.</span>
          {account && <SyncButton installationId={account.installationId} label="Refresh" />}
        </li>
      </ol>
    </section>
  );
}
