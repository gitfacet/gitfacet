"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Check, Loader2, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { suggestName } from "@/lib/people";
import { identitiesUrl, inputClass, post } from "./identity-changes";
import type { PanelRepo } from "./identities-panel";

type Outcome = { email: string; repo: string; error: string | null };

/**
 * Asked right after an invitation: add the invited people to repositories too? Each repository
 * recognizes them by email once they sign in. One commit per person and repository.
 */
export function AddToRepos({ emails, repos, onClose }: { emails: string[]; repos: PanelRepo[]; onClose: () => void }) {
  const router = useRouter();
  const [, startTransition] = useTransition();
  const [names, setNames] = useState<string[]>(() => {
    const taken = repos.flatMap((r) => r.takenNames);
    return emails.map((email) => {
      const name = suggestName({ name: email, email }, taken);
      taken.push(name);
      return name;
    });
  });
  const [picked, setPicked] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [outcomes, setOutcomes] = useState<Outcome[]>([]);
  const done = (email: string, repo: string) => outcomes.some((o) => o.email === email && o.repo === repo && !o.error);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    const next = outcomes.filter((o) => !o.error);
    // One at a time: each commit sits on the previous one.
    for (const repo of repos.filter((r) => picked.includes(r.id)))
      for (const [i, email] of emails.entries()) {
        if (done(email, repo.name)) continue; // added on an earlier try
        const r = await post(identitiesUrl(repo.id), { action: "add_user", name: names[i], email, admin: false });
        next.push({ email, repo: repo.name, error: r.ok ? null : r.message });
        setOutcomes([...next]);
      }
    setBusy(false);
    startTransition(() => router.refresh());
    if (next.every((o) => !o.error)) setPicked([]);
  }

  const added = outcomes.filter((o) => !o.error);
  return (
    <form onSubmit={submit} className="space-y-3 rounded-lg border bg-muted/30 p-3 text-sm">
      <div>
        <p className="font-medium">Add {emails.length === 1 ? "them" : "these people"} to a repository too?</p>
        <p className="text-xs text-muted-foreground">Without it they can sign in, but not clone anything. You can also do it later in the Identities tab.</p>
      </div>
      <ul className="space-y-2">
        {emails.map((email, i) => (
          <li key={email} className="flex flex-wrap items-center gap-2">
            <span className="min-w-0 flex-1 basis-40 truncate">{email}</span>
            <label className="flex items-center gap-2 text-xs text-muted-foreground">
              Name in repositories
              <input
                required
                disabled={busy || added.some((o) => o.email === email)}
                value={names[i]}
                onChange={(e) => setNames(names.map((n, j) => (j === i ? e.target.value.toLowerCase() : n)))}
                className={`${inputClass} w-36 bg-background font-mono text-foreground`}
              />
            </label>
          </li>
        ))}
      </ul>
      <fieldset className="space-y-1.5" disabled={busy}>
        <legend className="mb-1 text-xs text-muted-foreground">Repositories</legend>
        {repos.map((r) => (
          <label key={r.id} className="flex items-center gap-2 font-mono text-xs">
            <input type="checkbox" checked={picked.includes(r.id)} onChange={(e) => setPicked(e.target.checked ? [...picked, r.id] : picked.filter((id) => id !== r.id))} />
            {r.name}
          </label>
        ))}
      </fieldset>
      <ul aria-live="polite" className="space-y-1 text-xs">
        {outcomes.map((o) => (
          <li key={`${o.email} ${o.repo}`} className={o.error ? "text-destructive" : "flex items-center gap-1 text-emerald-700 dark:text-emerald-400"}>
            {!o.error && <Check className="size-3" />}
            {o.error ? `${o.email} wasn't added to ${o.repo}: ${o.error}` : `${o.email} added to ${o.repo}`}
          </li>
        ))}
      </ul>
      <div className="flex gap-2">
        <Button type="submit" size="sm" disabled={busy || picked.length === 0 || names.some((n) => !n)}>
          {busy ? <Loader2 className="animate-spin" /> : <Plus />}
          Add and commit
        </Button>
        <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onClose}>
          {added.length ? "Done" : "Not now"}
        </Button>
      </div>
    </form>
  );
}
