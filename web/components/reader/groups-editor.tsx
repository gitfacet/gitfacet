"use client";

import { useMemo, useState } from "react";
import Link from "next/link";
import { Bot, ChevronRight, Lock, Plus, Search, Trash2, Undo2, Users, X } from "lucide-react";
import { ReviewCommit } from "@/components/commit-dialog";
import { useLanded } from "@/components/team/identity-changes";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import type { Role } from "@/lib/acl";
import { ALL_GROUP, groupNameError, type GroupRequest, type GroupRow, type Identity } from "@/lib/groups";

const ROLE_WORD: Record<Role, string> = { admin: "Full access", write: "Can edit", read: "Can view" };
const COLORS = ["bg-sky-600", "bg-emerald-600", "bg-amber-600", "bg-rose-600", "bg-violet-600", "bg-teal-600", "bg-orange-600", "bg-indigo-600"];

const inputClass =
  "h-8 w-full rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30";

function colorOf(name: string) {
  let h = 0;
  for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return COLORS[h % COLORS.length];
}

function Avatar({ name, service, className = "" }: { name: string; service?: boolean; className?: string }) {
  return (
    <span
      title={name}
      className={`inline-flex size-6 shrink-0 items-center justify-center rounded-full text-[10px] font-semibold text-white uppercase ring-2 ring-background ${service ? "bg-muted-foreground" : colorOf(name)} ${className}`}
    >
      {service ? <Bot className="size-3.5" /> : name.slice(0, 2)}
    </span>
  );
}

function Avatars({ names, services }: { names: string[]; services: Set<string> }) {
  if (names.length === 0) return <span className="text-muted-foreground">No members</span>;
  const shown = names.slice(0, 5);
  return (
    <span className="flex items-center">
      {shown.map((n, i) => (
        <Avatar key={n} name={n} service={services.has(n)} className={i ? "-ml-1.5" : ""} />
      ))}
      {names.length > shown.length && <span className="ml-1.5 text-xs text-muted-foreground">+{names.length - shown.length}</span>}
    </span>
  );
}

const folderLabel = (dir: string) => (dir ? `${dir}/` : "/ (whole repository)");

type Props = {
  repoId: string;
  rows: GroupRow[];
  identities: Identity[];
  /** Folder → reader page. */
  links: Record<string, string>;
  /** The reader is a repository admin of this head: the server checks it again on every change. */
  editable: boolean;
  initial?: string | null;
};

type Pending = { title: string; body: GroupRequest; destructive?: boolean };

/** The groups of `.org/groups/`, Notion-style: a table, and a panel to change the selected one. */
export function GroupsEditor({ repoId, rows, identities, links, editable, initial }: Props) {
  const { landed, status } = useLanded();
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(rows.some((r) => r.name === initial) ? initial! : null);
  /** `null`: the selected group as committed. `name` only matters for a new group. */
  const [draft, setDraft] = useState<{ name: string; members: string[] } | null>(null);
  const [creating, setCreating] = useState(false);
  const [pending, setPending] = useState<Pending | null>(null);

  const services = useMemo(() => new Set(identities.filter((i) => i.service).map((i) => i.name)), [identities]);
  const row = creating ? null : (rows.find((r) => r.name === selected) ?? null);
  const shown = rows.filter((r) => !query || r.name.includes(query.toLowerCase().replace(/^@/, "")) || r.members.some((m) => m.includes(query.toLowerCase())));

  function select(name: string | null) {
    setCreating(false);
    setDraft(null);
    setSelected(name);
  }

  function startNew() {
    setSelected(null);
    setCreating(true);
    setDraft({ name: "", members: [] });
  }

  return (
    <div className="space-y-4">
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_320px]">
        <section className="min-w-0">
          <div className="mb-3 flex items-center gap-2">
            <label className="relative flex-1">
              <Search className="pointer-events-none absolute top-2 left-2.5 size-4 text-muted-foreground" />
              <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search groups or people" aria-label="Search groups" className={`${inputClass} pl-8`} />
            </label>
            {editable && (
              <Button size="sm" onClick={startNew}>
                <Plus /> New group
              </Button>
            )}
          </div>
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm">
              <thead>
                <tr className="border-b text-xs text-muted-foreground">
                  <th scope="col" className="px-2 py-2 font-medium">
                    Group
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Members
                  </th>
                  <th scope="col" className="px-2 py-2 font-medium">
                    Used by
                  </th>
                  <th scope="col" className="w-6" />
                </tr>
              </thead>
              <tbody>
                {shown.map((r) => {
                  const on = !creating && r.name === selected;
                  return (
                    <tr
                      key={r.name}
                      onClick={() => select(on ? null : r.name)}
                      aria-selected={on}
                      className={`cursor-pointer border-b align-middle last:border-b-0 hover:bg-muted/60 ${on ? "bg-muted" : ""}`}
                    >
                      <th scope="row" className="px-2 py-2.5 font-normal">
                        <button type="button" className="flex items-center gap-2 text-left outline-none focus-visible:underline" onClick={(e) => (e.stopPropagation(), select(on ? null : r.name))}>
                          <span className="flex size-7 shrink-0 items-center justify-center rounded-md bg-muted text-muted-foreground">
                            {r.name === ALL_GROUP ? <Users className="size-4" /> : <span className="text-xs font-semibold uppercase">{r.name[0]}</span>}
                          </span>
                          <span>
                            <span className="block font-medium">@{r.name}</span>
                            {r.name === ALL_GROUP && <span className="block text-xs text-muted-foreground">Built in · everyone in the directory</span>}
                          </span>
                        </button>
                      </th>
                      <td className="px-2 py-2.5">
                        <Avatars names={r.members} services={services} />
                      </td>
                      <td className="px-2 py-2.5">
                        {r.grants.length ? (
                          <span className="flex flex-wrap gap-1">
                            {r.grants.slice(0, 3).map((g) => (
                              <Badge key={g.dir} variant="outline" className="font-normal">
                                <span className="font-mono">{g.dir ? `${g.dir}/` : "/"}</span> · {ROLE_WORD[g.role]}
                              </Badge>
                            ))}
                            {r.grants.length > 3 && <span className="text-xs text-muted-foreground">+{r.grants.length - 3}</span>}
                          </span>
                        ) : (
                          <span className="text-muted-foreground">{editable && r.hiddenGrants ? "Folders you can't open" : "Not used yet"}</span>
                        )}
                      </td>
                      <td className="pr-2 text-muted-foreground">{r.name === ALL_GROUP ? <Lock className="size-3.5" /> : <ChevronRight className="size-4" />}</td>
                    </tr>
                  );
                })}
                {shown.length === 0 && (
                  <tr>
                    <td colSpan={4} className="px-2 py-6 text-center text-muted-foreground">
                      No group matches “{query}”.
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        </section>

        {(row || creating) && (
          <Panel
            key={creating ? "+new" : row!.name}
            row={row}
            draft={draft}
            setDraft={setDraft}
            identities={identities}
            services={services}
            taken={rows.map((r) => r.name)}
            links={links}
            editable={editable && (creating || row!.name !== ALL_GROUP)}
            onClose={() => select(null)}
            onReview={setPending}
          />
        )}
      </div>
      {status}
      {pending && (
        <ReviewCommit
          title={pending.title}
          url={`/api/org/repos/${encodeURIComponent(repoId)}/groups`}
          body={pending.body as unknown as Record<string, unknown>}
          destructive={pending.destructive}
          onClose={() => setPending(null)}
          onCommitted={(commit) => {
            const name = pending.body.action === "delete" ? null : pending.body.name;
            setPending(null);
            setCreating(false);
            setDraft(null);
            setSelected(name);
            landed(commit);
          }}
        />
      )}
    </div>
  );
}

type PanelProps = {
  /** `null` for a new group. */
  row: GroupRow | null;
  draft: { name: string; members: string[] } | null;
  setDraft: (d: { name: string; members: string[] } | null) => void;
  identities: Identity[];
  services: Set<string>;
  taken: string[];
  links: Record<string, string>;
  editable: boolean;
  onClose: () => void;
  onReview: (p: Pending) => void;
};

function Panel({ row, draft, setDraft, identities, services, taken, links, editable, onClose, onReview }: PanelProps) {
  const [search, setSearch] = useState("");
  const committed = row?.members ?? [];
  const members = draft?.members ?? committed;
  const name = row ? row.name : (draft?.name ?? "");
  const added = members.filter((m) => !committed.includes(m));
  const removed = committed.filter((m) => !members.includes(m));
  const dirty = !row || added.length > 0 || removed.length > 0;
  const nameError = row ? null : name && taken.includes(name) ? `@${name} already exists.` : name ? groupNameError(name) : null;
  const grants = row?.grants ?? [];
  const isAll = row?.name === ALL_GROUP;

  const candidates = identities.filter((i) => !members.includes(i.name) && i.name.includes(search.trim().toLowerCase())).slice(0, 6);
  const setMembers = (next: string[]) => setDraft({ name, members: next });
  const add = (who: string) => {
    setMembers([...members, who]);
    setSearch("");
  };

  return (
    <aside aria-label={row ? `Group @${row.name}` : "New group"} className="self-start rounded-xl border bg-card p-4 text-sm lg:sticky lg:top-14">
      <div className="mb-3 flex items-start justify-between gap-2">
        <div className="min-w-0">
          {row ? (
            <>
              <h2 className="truncate text-base font-semibold">@{row.name}</h2>
              <p className="text-xs text-muted-foreground">
                {isAll ? "Built in: everyone in the directory" : <span className="font-mono">.org/groups/{row.name}.yaml</span>} · {committed.length}{" "}
                {committed.length === 1 ? "member" : "members"}
              </p>
            </>
          ) : (
            <>
              <h2 className="text-base font-semibold">New group</h2>
              <label className="mt-2 flex items-center gap-1">
                <span className="text-muted-foreground">@</span>
                <input
                  autoFocus
                  value={name}
                  onChange={(e) => setDraft({ name: e.target.value.toLowerCase().replace(/\s+/g, "-"), members })}
                  placeholder="design-team"
                  aria-label="Group name"
                  aria-invalid={!!nameError}
                  className={inputClass}
                />
              </label>
              {nameError && <p className="mt-1 text-xs text-destructive">{nameError}</p>}
            </>
          )}
        </div>
        <Button variant="ghost" size="icon-sm" aria-label="Close" onClick={onClose}>
          <X />
        </Button>
      </div>

      <p className="mt-4 mb-1.5 text-[11px] font-semibold tracking-wide text-muted-foreground uppercase">Members</p>
      {editable && (
        <div className="relative mb-1">
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && search && candidates[0]) {
                e.preventDefault();
                add(candidates[0].name);
              }
            }}
            placeholder="Add people or service accounts"
            aria-label="Add a member"
            className={inputClass}
          />
          {search && (
            <ul className="absolute inset-x-0 top-9 z-20 overflow-hidden rounded-lg border bg-popover shadow-md">
              {candidates.map((c) => (
                <li key={c.name}>
                  <button type="button" onClick={() => add(c.name)} className="flex w-full items-center gap-2 px-2.5 py-1.5 text-left hover:bg-muted">
                    <Avatar name={c.name} service={c.service} />
                    {c.name}
                    {c.service && <span className="text-xs text-muted-foreground">service account</span>}
                  </button>
                </li>
              ))}
              {candidates.length === 0 && <li className="px-2.5 py-1.5 text-muted-foreground">Nobody else in the directory matches.</li>}
            </ul>
          )}
        </div>
      )}
      <ul>
        {[...members, ...removed].map((m) => {
          const gone = removed.includes(m);
          return (
            <li key={m} className={`flex items-center gap-2 py-1.5 ${added.includes(m) ? "-ml-2 border-l-2 border-emerald-500 pl-1.5" : ""}`}>
              <Avatar name={m} service={services.has(m)} className={gone ? "opacity-40" : ""} />
              <span className={`min-w-0 flex-1 truncate ${gone ? "text-muted-foreground line-through" : ""}`}>{m}</span>
              {services.has(m) && <Badge variant="secondary">service</Badge>}
              {added.includes(m) && <Badge variant="outline">new</Badge>}
              {editable &&
                (gone ? (
                  <Button variant="ghost" size="icon-xs" aria-label={`Keep ${m}`} onClick={() => setMembers([...members, m])}>
                    <Undo2 />
                  </Button>
                ) : (
                  <Button variant="ghost" size="icon-xs" aria-label={`Remove ${m}`} onClick={() => setMembers(members.filter((x) => x !== m))}>
                    <X />
                  </Button>
                ))}
            </li>
          );
        })}
        {members.length + removed.length === 0 && <li className="py-1.5 text-muted-foreground">Nobody yet.</li>}
      </ul>

      {row && (
        <>
          <p className="mt-4 mb-1 text-[11px] font-semibold tracking-wide text-muted-foreground uppercase">Grants</p>
          {grants.length ? (
            <ul>
              {grants.map((g) => (
                <li key={g.dir} className="flex items-center justify-between gap-2 py-1">
                  <Link href={links[g.dir] ?? "#"} className="truncate font-mono text-xs hover:underline">
                    {folderLabel(g.dir)}
                  </Link>
                  <Badge variant="outline" className="font-normal">
                    {ROLE_WORD[g.role]}
                  </Badge>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-muted-foreground">{editable && row.hiddenGrants ? "Only folders you can't open." : "No folder grants it yet. Share a folder with it from the reader."}</p>
          )}
        </>
      )}

      {editable && row && (added.length > 0 || removed.length > 0) && grants.length > 0 && (
        <div className="mt-3 space-y-1 rounded-lg bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:text-amber-200">
          {added.length > 0 && (
            <p>
              <b>{added.join(", ")}</b> will get {grants.map((g) => `${ROLE_WORD[g.role]} on ${folderLabel(g.dir)}`).join(", ")}.
            </p>
          )}
          {removed.length > 0 && (
            <p>
              <b>{removed.join(", ")}</b> will lose what @{row.name} gives them, unless another rule grants it.
            </p>
          )}
        </div>
      )}

      {editable && (
        <div className="mt-4 flex flex-wrap items-center gap-2 border-t pt-3">
          <Button
            size="sm"
            disabled={!dirty || !name || !!nameError}
            onClick={() =>
              onReview({
                title: row ? `Update @${row.name}` : `Create @${name}`,
                body: { action: row ? "update" : "create", name, members },
              })
            }
          >
            Review &amp; commit
          </Button>
          {row && dirty && (
            <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>
              Discard
            </Button>
          )}
          {row && (
            <Button
              size="sm"
              variant="ghost"
              className="ml-auto text-destructive hover:text-destructive"
              disabled={grants.length > 0 || row.hiddenGrants}
              title={grants.length > 0 || row.hiddenGrants ? "Folders still grant this group: remove those grants first." : undefined}
              onClick={() => onReview({ title: `Delete @${row.name}`, body: { action: "delete", name: row.name }, destructive: true })}
            >
              <Trash2 /> Delete
            </Button>
          )}
        </div>
      )}
      {!editable && !isAll && <p className="mt-4 border-t pt-3 text-xs text-muted-foreground">Only repository admins can change groups.</p>}
      {isAll && <p className="mt-4 border-t pt-3 text-xs text-muted-foreground">@all follows the directory: add or remove people in Identities.</p>}
    </aside>
  );
}
