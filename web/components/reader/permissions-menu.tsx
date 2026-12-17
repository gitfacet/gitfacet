"use client";

import { useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { Bot, ChevronDown, GitCommitHorizontal, KeyRound, Plus, Unlink } from "lucide-react";
import { ReviewCommit, type Commit } from "@/components/commit-dialog";
import { displayName, PrincipalAvatar, ROLE_PLAIN, RoleSelect } from "@/components/access";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger } from "@/components/ui/select";
import type { Role } from "@/lib/acl";
import type { FolderAccess } from "@/lib/folder-access";
import { changeInherited, detach, hasNoEffect, inheritedRole, setGrant, startingRole } from "@/lib/access-draft";

type Editable = Extract<FolderAccess, { kind: "edit" }>;
type Draft = Pick<Editable, "inherit" | "grants">;

const sameRules = (a: Draft, b: Draft) =>
  a.inherit === b.inherit && a.grants.length === b.grants.length && a.grants.every((g) => b.grants.some((h) => h.principal === g.principal && h.role === g.role));

/** The reader's Permissions button: a menu to change who has access to the page's folder, then the commit pop-up. */
export function PermissionsMenu({ access, repoName, url, explorerHref }: { access: FolderAccess; repoName: string; url: string; explorerHref: string }) {
  const router = useRouter();
  const [open, setOpen] = useState(false);
  const [reviewing, setReviewing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [committed, setCommitted] = useState<Commit | null>(null);
  // Edits belong to the file they were made on: once it changes, the menu shows the new rules.
  const [edits, setEdits] = useState<{ baseText: string | null; draft: Draft } | null>(null);

  const label = access.dir ? `${access.dir}/` : repoName;
  const editable = access.kind === "edit" ? access : null;
  const draft: Draft | null = editable && (edits && edits.baseText === editable.baseText ? edits.draft : { inherit: editable.inherit, grants: editable.grants });
  // After a commit the page still holds the old rules for a moment: the draft is what was committed.
  const dirty = !!editable && !!draft && !committed && !sameRules(draft, editable);

  function change(next: Draft) {
    if (!editable) return;
    setError(null);
    setCommitted(null);
    setEdits({ baseText: editable.baseText, draft: next });
  }

  return (
    <>
      <Popover
        open={open}
        onOpenChange={(next) => {
          setOpen(next);
          if (next && !dirty) {
            setError(null);
            setCommitted(null);
            setEdits(null);
          }
        }}
      >
        <PopoverTrigger className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 hover:bg-muted hover:text-foreground data-popup-open:bg-muted data-popup-open:text-foreground">
          <KeyRound className="size-3.5" />
          Permissions
          {dirty && (
            <span className="size-1.5 rounded-full bg-amber-500">
              <span className="sr-only">Changes not committed</span>
            </span>
          )}
          <ChevronDown className="size-3 opacity-60" />
        </PopoverTrigger>
        <PopoverContent align="end" className="w-96">
          <PopoverTitle className="truncate px-2 py-1.5 text-xs text-muted-foreground">
            Who can access <span className="font-mono">{label}</span>
          </PopoverTitle>
          {editable && draft ? (
            <Rules access={editable} draft={draft} repoName={repoName} onChange={change} />
          ) : (
            <div className="space-y-1 px-2 py-1.5">
              <p>{access.role === "none" ? "You don't have access to this folder." : `You have: ${ROLE_PLAIN[access.role].label}.`}</p>
              <p className="text-xs text-muted-foreground">
                {access.kind === "blocked"
                  ? access.reason
                  : access.role === "admin"
                    ? "The .org folder is only for repository admins. It can't be shared."
                    : "Only people with Full access here can see and change who has access."}
              </p>
            </div>
          )}
          {error && (
            <p role="alert" className="px-2 py-1.5 text-xs text-destructive">
              {error}
            </p>
          )}
          {committed && (
            <p role="status" className="px-2 py-1.5 text-xs text-muted-foreground">
              Committed{" "}
              {committed.commitUrl ? <a href={committed.commitUrl} target="_blank" rel="noreferrer noopener" className="font-mono underline underline-offset-2 hover:text-foreground">{committed.commitSha.slice(0, 7)}</a> : <span className="font-mono">{committed.commitSha.slice(0, 7)}</span>}
              . Clones pick up the new access on their next fetch.
            </p>
          )}
          <div className="mt-1 flex items-center gap-2 border-t px-2 pt-2 pb-1">
            <Link href={explorerHref} className="mr-auto text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline">
              Permissions explorer
            </Link>
            {dirty && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setEdits(null);
                  setError(null);
                }}
              >
                Discard
              </Button>
            )}
            {editable && (
              <Button
                size="sm"
                disabled={!dirty}
                onClick={() => {
                  setError(null);
                  setOpen(false);
                  setReviewing(true);
                }}
              >
                <GitCommitHorizontal />
                Commit
              </Button>
            )}
          </div>
        </PopoverContent>
      </Popover>
      {reviewing && editable && draft && (
        <ReviewCommit
          title={
            <>
              Change who has access to <span className="font-mono">{label}</span>
            </>
          }
          url={url}
          body={{ dir: editable.dir, baseText: editable.baseText, inherit: draft.inherit, grants: draft.grants }}
          onClose={() => {
            setReviewing(false);
            setOpen(true);
          }}
          onCommitted={(commit) => {
            setReviewing(false);
            setCommitted(commit);
            setOpen(true);
            router.refresh();
          }}
          onRefused={(code, message) => {
            setReviewing(false);
            setOpen(true);
            if (code === "conflict") {
              setError("Someone else changed this folder's access, so nothing was written. This is their version: make your change again.");
              router.refresh();
            } else setError(message);
          }}
        />
      )}
    </>
  );
}

function Principal({ principal, service }: { principal: string; service: boolean }) {
  if (service)
    return (
      <span className="inline-flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground">
        <Bot className="size-3.5" />
      </span>
    );
  return <PrincipalAvatar principal={principal} className="size-6 text-[11px] [&_svg]:size-3.5" />;
}

type Restriction = { title: string; next: Draft };

function Section({ children, action }: { children: React.ReactNode; action?: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-2 px-2 pt-2.5 pb-1 text-xs font-medium text-muted-foreground">
      <span className="min-w-0 truncate">{children}</span>
      {action}
    </div>
  );
}

function Rules({ access, draft, repoName, onChange }: { access: Editable; draft: Draft; repoName: string; onChange: (next: Draft) => void }) {
  const [restriction, setRestriction] = useState<Restriction | null>(null);
  const isService = (p: string) => access.services.includes(p);
  const here = access.dir ? `${access.dir}/` : repoName;
  const parent = (() => {
    const i = access.dir.lastIndexOf("/");
    return i < 0 ? repoName : `${access.dir.slice(0, i)}/`;
  })();
  const inheriting = draft.inherit && access.dir !== "";
  const inherited = inheriting ? access.inherited : [];
  const missing = [
    { label: "Groups", principals: access.groups },
    { label: "People", principals: access.people },
    { label: "Service accounts", principals: access.services },
  ]
    .map((s) => ({ ...s, principals: s.principals.filter((p) => !draft.grants.some((g) => g.principal === p)) }))
    .filter((s) => s.principals.length > 0);

  const lost = access.hiddenParents ? " Access given by parent folders you can't read isn't copied: the people it covers lose access here." : "";
  const detachText = `${here} will stop following ${parent}: everyone who has access through it is copied here, so nobody loses access now, but later changes above won't apply here.${lost}`;

  function onInherited(principal: string, role: Role | null) {
    const { restricts, next } = changeInherited(draft, access.inherited, principal, role);
    if (!restricts) return onChange(next);
    setRestriction({ title: role ? `Lower ${displayName(principal)} to ${ROLE_PLAIN[role].label} here?` : `Remove ${displayName(principal)} here?`, next });
  }

  if (restriction)
    return (
      <div role="alertdialog" aria-label={restriction.title} className="m-1 space-y-2 rounded-lg bg-amber-500/10 p-3 text-sm">
        <p className="font-medium">{restriction.title}</p>
        <p className="text-xs text-muted-foreground">Access given by parent folders can only be narrowed by detaching this folder from them. {detachText}</p>
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" size="sm" onClick={() => setRestriction(null)}>
            Cancel
          </Button>
          <Button
            size="sm"
            onClick={() => {
              onChange(restriction.next);
              setRestriction(null);
            }}
          >
            Detach and continue
          </Button>
        </div>
      </div>
    );

  return (
    <>
      {missing.length > 0 && (
        <Select
          items={missing.flatMap((s) => s.principals.map((p) => ({ value: p, label: displayName(p) })))}
          value={null}
          onValueChange={(v) => v && onChange(setGrant(draft, String(v), startingRole(draft, access.inherited, String(v), isService(String(v)))))}
        >
          <SelectTrigger size="sm" className="mb-1 w-full text-muted-foreground">
            <span className="flex items-center gap-2">
              <Plus className="size-3.5" /> Add people, groups or service accounts
            </span>
          </SelectTrigger>
          <SelectContent alignItemWithTrigger={false} className="max-h-72">
            {missing.map((s) => (
              <SelectGroup key={s.label}>
                <SelectLabel>{s.label}</SelectLabel>
                {s.principals.map((p) => (
                  <SelectItem key={p} value={p}>
                    <Principal principal={p} service={isService(p)} />
                    {displayName(p)}
                  </SelectItem>
                ))}
              </SelectGroup>
            ))}
          </SelectContent>
        </Select>
      )}
      <div className="max-h-[min(22rem,55dvh)] overflow-y-auto">
        {access.dir !== "" && !draft.inherit && (
          <div className="mx-1 mt-1 flex items-start gap-2 rounded-lg bg-muted/70 px-2.5 py-2 text-xs text-muted-foreground">
            <Unlink className="mt-0.5 size-3.5 shrink-0" />
            <p className="flex-1">
              <span className="font-medium text-foreground">Detached from parent folders.</span> Only the people below have access to {here}; changes to {parent} don&apos;t
              apply here.
            </p>
            <button type="button" onClick={() => onChange({ ...draft, inherit: true })} className="shrink-0 font-medium text-foreground underline-offset-4 hover:underline">
              Inherit again
            </button>
          </div>
        )}

        {inheriting && (
          <>
            <Section
              action={
                <button
                  type="button"
                  onClick={() => setRestriction({ title: `Detach ${here} from parent folders?`, next: detach(draft, access.inherited) })}
                  className="shrink-0 font-normal hover:text-foreground hover:underline"
                >
                  Detach
                </button>
              }
            >
              Inherited from {parent}
            </Section>
            <ul>
              {inherited.map((g) => (
                <li key={g.principal} className="flex items-center gap-2 rounded-md py-1 pl-2 hover:bg-muted/40">
                  <Principal principal={g.principal} service={isService(g.principal)} />
                  <span className="min-w-0 flex-1 truncate">
                    {displayName(g.principal)} <span className="text-xs text-muted-foreground">· {g.from ? `${g.from}/` : repoName}</span>
                  </span>
                  <RoleSelect role={g.role} onChange={(role) => onInherited(g.principal, role)} service={isService(g.principal)} label={`Inherited access of ${displayName(g.principal)}`} />
                </li>
              ))}
              {inherited.length === 0 && <li className="px-2 py-1 text-muted-foreground">Nobody you can see.</li>}
            </ul>
            {access.hiddenParents && <p className="px-2 py-1 text-xs text-muted-foreground">More people have access through parent folders you can&apos;t read.</p>}
          </>
        )}

        <Section>{inheriting ? `Added on ${here}` : `Access to ${here}`}</Section>
        <ul>
          {draft.grants.map((g) => {
            const from = inheritedRole(draft, access.inherited, g.principal);
            return (
              <li key={g.principal} className="flex items-center gap-2 rounded-md py-1 pl-2 hover:bg-muted/40">
                <Principal principal={g.principal} service={isService(g.principal)} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-medium">{displayName(g.principal)}</span>
                  {from && (
                    <span className="block truncate text-xs text-muted-foreground">
                      {hasNoEffect(draft, access.inherited, g) ? `No effect: already ${ROLE_PLAIN[from].label} from ${parent}` : `Raised from ${ROLE_PLAIN[from].label}`}
                    </span>
                  )}
                </span>
                <RoleSelect role={g.role} onChange={(role) => onChange(setGrant(draft, g.principal, role))} service={isService(g.principal)} label={`Access of ${displayName(g.principal)}`} />
              </li>
            );
          })}
          {draft.grants.length === 0 && (
            <li className="px-2 py-1 text-muted-foreground">
              {inheriting ? `Nothing added: ${here} has the same access as ${parent}.` : access.dir === "" ? "No one has access yet." : "No one has access: add someone with Full access."}
            </li>
          )}
        </ul>
      </div>
      <p className="px-2 pt-2 pb-1 text-xs text-muted-foreground">
        {inheriting ? "Access adds up: a folder can give more than its parents, not less. " : ""}Repository admins are the people with Full access to the root folder.
      </p>
    </>
  );
}
