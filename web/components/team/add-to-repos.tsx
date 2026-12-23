"use client";

import { useState, useTransition } from "react";
import { useRouter } from "next/navigation";
import { Check, Plus } from "lucide-react";
import { ReviewCommit, type Commit } from "@/components/commit-dialog";
import { Button } from "@/components/ui/button";
import { suggestName } from "@/lib/people";
import type { RootAccess } from "@/lib/identities";
import { identitiesUrl, inputClass } from "./identity-changes";

/** A repository someone can be added to. */
export type PanelRepo = {
  id: string;
  name: string;
  takenNames: string[];
  /** Repository admins only: whether someone newly listed, without rules of their own, sees anything (through `@all`). */
  newcomerSees?: boolean;
};

/** A repository to add people to, and what they get on its root folder. */
export type RepoPick = { id: string; access: RootAccess };

/** Folder roles keep their usual labels (format-permissions spec); "none" depends on what @all gets. */
const ACCESS_LABEL: Record<Exclude<RootAccess, "none">, string> = { read: "Can view", write: "Can edit", admin: "Full access" };
const noneLabel = (repo: PanelRepo) => (repo.newcomerSees === false ? "No access" : "What everyone gets");

/** Picking a repository starts with access to something: nothing more where @all already gives some. */
export const defaultAccess = (repo: PanelRepo): RootAccess => (repo.newcomerSees === false ? "read" : "none");

/** " with edit access", for a line of text. */
function accessText(access: RootAccess): string {
  return access === "admin" ? " as admin" : access === "write" ? " with edit access" : access === "read" ? " with view access" : "";
}

/** Someone just invited, and the repositories picked for them. */
export type Invitee = { email: string; picks: RepoPick[] };

/** What someone added to `repo` will see there once they sign in. */
export function outlook(repo: PanelRepo, access: RootAccess): string {
  const closed = "except folders that don't inherit";
  if (access === "admin") return `Reads, edits and manages access from the root folder down, ${closed}, and can add people.`;
  if (access === "write") return `Reads and edits from the root folder down, ${closed}.`;
  if (access === "read") return `Reads from the root folder down, ${closed}.`;
  if (repo.newcomerSees === false) return "Sees nothing until a rule grants them access: @all has no rights here.";
  return "Sees what @all can see.";
}

/** "acme/finance (admin), acme/handbook", or "no repository". */
export function describePicks(picks: RepoPick[], repos: PanelRepo[]): string {
  const named = repos.flatMap((r) => {
    const pick = picks.find((p) => p.id === r.id);
    return pick ? [`${r.name}${pick.access === "none" ? "" : ` (${ACCESS_LABEL[pick.access].toLowerCase()})`}`] : [];
  });
  return named.length ? named.join(", ") : "no repository";
}

/** What someone added to `repo` gets on its root folder. */
export function AccessSelect({ repo, value, onChange }: { repo: PanelRepo; value: RootAccess; onChange: (access: RootAccess) => void }) {
  return (
    <select aria-label={`Access to ${repo.name}`} value={value} onChange={(e) => onChange(e.target.value as RootAccess)} className="h-7 rounded-md border bg-background px-2 text-xs">
      <option value="none">{noneLabel(repo)}</option>
      <option value="read">{ACCESS_LABEL.read}</option>
      <option value="write">{ACCESS_LABEL.write}</option>
      <option value="admin">{ACCESS_LABEL.admin}</option>
    </select>
  );
}

/** One checkbox per repository, and what they get on its root folder once it is picked. */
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
                <input type="checkbox" checked={!!pick} onChange={(e) => set(r.id, e.target.checked ? { id: r.id, access: defaultAccess(r) } : null)} />
                <span className="truncate">{r.name}</span>
              </label>
              {pick && <AccessSelect repo={r} value={pick.access} onChange={(access) => set(r.id, { id: r.id, access })} />}
            </div>
            {pick && <p className="pl-6 text-xs text-muted-foreground">{outlook(r, pick.access)}</p>}
          </li>
        );
      })}
    </ul>
  );
}

/** One commit: these people, added to this repository, with the same access. */
type Group = { key: string; repo: PanelRepo; access: RootAccess; emails: string[] };

function groupsOf(people: Invitee[], repos: PanelRepo[]): Group[] {
  return repos.flatMap((repo) =>
    (["admin", "write", "read", "none"] as RootAccess[]).flatMap((access) => {
      const emails = people.filter((p) => p.picks.some((k) => k.id === repo.id && k.access === access)).map((p) => p.email);
      return emails.length ? [{ key: `${repo.id}:${access}`, repo, access, emails }] : [];
    }),
  );
}

/**
 * After an invitation: adds the invited people to the repositories picked for each of them. Each
 * repository recognizes them by email once they sign in. One commit per repository (two when some are
 * admins there and some aren't), reviewed one after the other.
 */
export function AddToRepos({ people, repos, onClose }: { people: Invitee[]; repos: PanelRepo[]; onClose: () => void }) {
  const router = useRouter();
  const [, startTransition] = useTransition();
  const [names, setNames] = useState<string[]>(() => {
    const taken = repos.flatMap((r) => r.takenNames);
    return people.map(({ email }) => {
      const name = suggestName({ name: email, email }, taken);
      taken.push(name);
      return name;
    });
  });
  const groups = groupsOf(people, repos);
  /** Commits left to review; the first one is on screen. */
  const [queue, setQueue] = useState<string[]>([]);
  const [added, setAdded] = useState<{ key: string; commit: Commit }[]>([]);
  const left = groups.filter((g) => !added.some((a) => a.key === g.key));
  const current = groups.find((g) => g.key === queue[0]);
  const nameOf = (email: string) => names[people.findIndex((p) => p.email === email)];
  const who = (emails: string[]) => (emails.length === 1 ? emails[0] : `${emails.length} people`);

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        setQueue(left.map((g) => g.key));
      }}
      className="space-y-3 rounded-lg border bg-muted/30 p-3 text-sm"
    >
      <div>
        <p className="font-medium">Add them to repositories</p>
        <p className="text-xs text-muted-foreground">Check each name, then review one commit per repository. Each person is written with the account made for their invitation, which becomes theirs when they first sign in with that email.</p>
      </div>
      <ul className="space-y-2">
        {people.map(({ email, picks }, i) => (
          <li key={email} className="flex flex-wrap items-center gap-x-3 gap-y-1">
            <span className="min-w-0 basis-40 truncate">{email}</span>
            <label className="flex items-center gap-2 text-xs text-muted-foreground">
              Name
              <input
                required
                aria-label={`Name of ${email} in repositories`}
                value={names[i]}
                onChange={(e) => setNames(names.map((n, j) => (j === i ? e.target.value.toLowerCase() : n)))}
                className={`${inputClass} w-32 bg-background font-mono text-foreground`}
              />
            </label>
            <span className="min-w-0 flex-1 basis-48 font-mono text-xs text-muted-foreground">{describePicks(picks, repos)}</span>
          </li>
        ))}
      </ul>
      <ul aria-live="polite" className="space-y-1 text-xs">
        {groups.map((g) => {
          const done = added.find((a) => a.key === g.key);
          return (
            <li key={g.key} className={`flex flex-wrap items-center gap-1 ${done ? "text-emerald-700 dark:text-emerald-400" : "text-muted-foreground"}`}>
              {done && <Check className="size-3" />}
              {done ? "Added" : "To add:"} {who(g.emails)} to <span className="font-mono">{g.repo.name}</span>
              {accessText(g.access)}
              {done && (done.commit.commitUrl ? <a href={done.commit.commitUrl} target="_blank" rel="noreferrer" className="font-mono underline">{done.commit.commitSha.slice(0, 7)}</a> : <span className="font-mono">{done.commit.commitSha.slice(0, 7)}</span>)}
            </li>
          );
        })}
      </ul>
      <div className="flex gap-2">
        {left.length > 0 && (
          <Button type="submit" size="sm" disabled={names.some((n) => !n)}>
            <Plus />
            {left.length === 1 ? "Review the commit" : `Review ${left.length} commits`}
          </Button>
        )}
        <Button type="button" variant="ghost" size="sm" onClick={onClose}>
          {added.length ? "Done" : "Not now"}
        </Button>
      </div>
      {current && (
        <ReviewCommit
          key={current.key}
          title={
            <>
              Add {who(current.emails)} to <span className="font-mono">{current.repo.name}</span>
              {accessText(current.access)}
            </>
          }
          note={queue.length > 1 ? `Then ${queue.length - 1} more ${queue.length === 2 ? "commit" : "commits"}` : undefined}
          url={identitiesUrl(current.repo.id)}
          body={{ action: "add_users", people: current.emails.map((email) => ({ name: nameOf(email), email })), access: current.access }}
          onClose={() => setQueue([])}
          onCommitted={(commit) => {
            setAdded([...added, { key: current.key, commit }]);
            setQueue(queue.slice(1));
            startTransition(() => router.refresh());
          }}
        />
      )}
    </form>
  );
}
