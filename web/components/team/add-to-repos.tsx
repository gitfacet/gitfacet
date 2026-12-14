"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Check, Plus } from "lucide-react";
import { ReviewCommit, type Commit } from "@/components/commit-dialog";
import { Button } from "@/components/ui/button";
import { suggestName } from "@/lib/people";
import { identitiesUrl, inputClass } from "./identity-changes";
import type { PanelRepo } from "./identities-panel";

/**
 * Asked right after an invitation: add the invited people to repositories too? Each repository
 * recognizes them by email once they sign in. One commit per repository, reviewed one after the other.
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
  /** Repositories left to review; the first one is on screen. */
  const [queue, setQueue] = useState<string[]>([]);
  const [added, setAdded] = useState<{ repo: string; commit: Commit }[]>([]);
  const current = repos.find((r) => r.id === queue[0]);
  const people = emails.map((email, i) => ({ name: names[i], email }));

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        setQueue(picked);
      }}
      className="space-y-3 rounded-lg border bg-muted/30 p-3 text-sm"
    >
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
                value={names[i]}
                onChange={(e) => setNames(names.map((n, j) => (j === i ? e.target.value.toLowerCase() : n)))}
                className={`${inputClass} w-36 bg-background font-mono text-foreground`}
              />
            </label>
          </li>
        ))}
      </ul>
      <fieldset className="space-y-1.5">
        <legend className="mb-1 text-xs text-muted-foreground">Repositories</legend>
        {repos.filter((r) => !added.some((a) => a.repo === r.name)).map((r) => (
          <label key={r.id} className="flex items-center gap-2 font-mono text-xs">
            <input type="checkbox" checked={picked.includes(r.id)} onChange={(e) => setPicked(e.target.checked ? [...picked, r.id] : picked.filter((id) => id !== r.id))} />
            {r.name}
          </label>
        ))}
      </fieldset>
      <ul aria-live="polite" className="space-y-1 text-xs">
        {added.map(({ repo, commit }) => (
          <li key={repo} className="flex items-center gap-1 text-emerald-700 dark:text-emerald-400">
            <Check className="size-3" />
            Added to {repo}
            <a href={commit.commitUrl} target="_blank" rel="noreferrer" className="font-mono underline">
              {commit.commitSha.slice(0, 7)}
            </a>
          </li>
        ))}
      </ul>
      <div className="flex gap-2">
        <Button type="submit" size="sm" disabled={picked.length === 0 || names.some((n) => !n)}>
          <Plus />
          Add
        </Button>
        <Button type="button" variant="ghost" size="sm" onClick={onClose}>
          {added.length ? "Done" : "Not now"}
        </Button>
      </div>
      {current && (
        <ReviewCommit
          key={current.id}
          title={
            <>
              Add {emails.length === 1 ? emails[0] : `${emails.length} people`} to <span className="font-mono">{current.name}</span>
            </>
          }
          note={queue.length > 1 ? `Then ${queue.length - 1} more ${queue.length === 2 ? "repository" : "repositories"}` : undefined}
          url={identitiesUrl(current.id)}
          body={{ action: "add_users", people }}
          onClose={() => setQueue([])}
          onCommitted={(commit) => {
            setAdded([...added, { repo: current.name, commit }]);
            setPicked(picked.filter((id) => id !== current.id));
            setQueue(queue.slice(1));
            startTransition(() => router.refresh());
          }}
        />
      )}
    </form>
  );
}
