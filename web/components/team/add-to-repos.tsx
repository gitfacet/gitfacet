"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Check, Plus } from "lucide-react";
import { ReviewCommit, type Commit } from "@/components/commit-dialog";
import { Button } from "@/components/ui/button";
import { suggestName } from "@/lib/people";
import { identitiesUrl, inputClass } from "./identity-changes";
import type { PanelRepo } from "./identities-panel";

/** A repository to add people to, and whether as repository admins. */
export type RepoPick = { id: string; admin: boolean };

/** What someone added to `repo` will see there once they sign in. */
function outlook(repo: PanelRepo, admin: boolean): string {
  if (admin) return "Sees and changes everything, and can add people.";
  if (repo.newcomerSees === false) return "Sees nothing until a rule grants them access: @all has no rights here.";
  return "Sees what @all can see.";
}

/** One checkbox per repository, and an Admin box once it is picked. */
export function RepoPicker({ repos, picked, onChange }: { repos: PanelRepo[]; picked: RepoPick[]; onChange: (picked: RepoPick[]) => void }) {
  const set = (id: string, pick: RepoPick | null) => onChange(pick ? [...picked.filter((p) => p.id !== id), pick] : picked.filter((p) => p.id !== id));
  return (
    <ul className="space-y-1.5">
      {repos.map((r) => {
        const pick = picked.find((p) => p.id === r.id);
        return (
          <li key={r.id} className="space-y-0.5">
            <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
              <label className="flex min-w-0 items-center gap-2 font-mono text-xs">
                <input type="checkbox" checked={!!pick} onChange={(e) => set(r.id, e.target.checked ? { id: r.id, admin: false } : null)} />
                <span className="truncate">{r.name}</span>
              </label>
              {pick && (
                <label className="flex items-center gap-2 text-xs">
                  <input type="checkbox" checked={pick.admin} onChange={(e) => set(r.id, { id: r.id, admin: e.target.checked })} />
                  Admin
                </label>
              )}
            </div>
            {pick && <p className="pl-6 text-xs text-muted-foreground">{outlook(r, pick.admin)}</p>}
          </li>
        );
      })}
    </ul>
  );
}

/**
 * After an invitation: add the invited people to repositories too, as admins or not. Each repository
 * recognizes them by email once they sign in. One commit per repository, reviewed one after the other.
 * `initial`: the repositories picked with the invitation.
 */
export function AddToRepos({ emails, repos, initial = [], onClose }: { emails: string[]; repos: PanelRepo[]; initial?: RepoPick[]; onClose: () => void }) {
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
  const [picked, setPicked] = useState<RepoPick[]>(initial);
  /** Repositories left to review; the first one is on screen. */
  const [queue, setQueue] = useState<string[]>([]);
  const [added, setAdded] = useState<{ repo: string; commit: Commit }[]>([]);
  const current = repos.find((r) => r.id === queue[0]);
  const currentPick = picked.find((p) => p.id === queue[0]);
  const people = emails.map((email, i) => ({ name: names[i], email }));

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        setQueue(picked.map((p) => p.id));
      }}
      className="space-y-3 rounded-lg border bg-muted/30 p-3 text-sm"
    >
      <div>
        <p className="font-medium">
          {initial.length ? `Add ${emails.length === 1 ? "them" : "these people"} to repositories` : `Add ${emails.length === 1 ? "them" : "these people"} to a repository too?`}
        </p>
        <p className="text-xs text-muted-foreground">
          {initial.length
            ? "Check their name, then review one commit per repository. They're recognized by email when they sign in."
            : "Without it they can sign in, but not clone anything. You can also do it later in the Identities tab."}
        </p>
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
        <RepoPicker repos={repos.filter((r) => !added.some((a) => a.repo === r.name))} picked={picked} onChange={setPicked} />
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
          {picked.length > 1 ? `Add to ${picked.length} repositories` : "Add"}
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
              {currentPick?.admin ? " as admin" : ""}
            </>
          }
          note={queue.length > 1 ? `Then ${queue.length - 1} more ${queue.length === 2 ? "repository" : "repositories"}` : undefined}
          url={identitiesUrl(current.id)}
          body={{ action: "add_users", people, admin: currentPick?.admin === true }}
          onClose={() => setQueue([])}
          onCommitted={(commit) => {
            setAdded([...added, { repo: current.name, commit }]);
            setPicked(picked.filter((p) => p.id !== current.id));
            setQueue(queue.slice(1));
            startTransition(() => router.refresh());
          }}
        />
      )}
    </form>
  );
}
