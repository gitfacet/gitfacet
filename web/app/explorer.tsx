"use client";

import { useEffect, useMemo, useState } from "react";
import { useRouter } from "next/navigation";
import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  FileCode,
  Eye,
  FileText,
  Folder,
  FolderOpen,
  GitBranch,
  GitPullRequest,
  Globe,
  KeyRound,
  Loader2,
  Lock,
  Package,
  Plus,
  RotateCcw,
  ShieldCheck,
  CircleCheck,
  Share2,
  TriangleAlert,
  Users,
} from "lucide-react";
import {
  baseName,
  dirChain,
  knownUsers,
  parentDir,
  resolve,
  visibilityMap,
  RANK,
  type Entry,
  type EntryType,
  type PermFile,
  type RepoModel,
  type Role,
  type RoleOrNone,
  type Scope,
  type Step,
} from "../lib/acl.ts";
import { cn } from "@/lib/utils";
import { blockedReason, droppedKeys, type DesiredGrant } from "../lib/permissions-edit.ts";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbLink,
  BreadcrumbList,
  BreadcrumbPage,
  BreadcrumbSeparator,
} from "@/components/ui/breadcrumb";

// `rawBase` : route serveur qui lit un fichier avec le jeton d'installation (dépôts privés).
// `permissionsUrl`: server route that saves a folder's access as a commit (absent: read-only).
type RepoInfo = { owner: string; name: string; url: string; rawBase?: string; permissionsUrl?: string };
type VisMap = ReturnType<typeof visibilityMap> | null;

const ADMIN_VIEW = "__admin__";

/* ─────────────────────────── small components ─────────────────────────── */

const ROLE_STYLE: Record<RoleOrNone, string> = {
  admin: "bg-violet-600 text-white dark:bg-violet-500",
  write: "bg-emerald-600 text-white dark:bg-emerald-500",
  read: "bg-sky-600 text-white dark:bg-sky-500",
  none: "border-border bg-transparent text-muted-foreground",
};
const ROLE_LABEL: Record<RoleOrNone, string> = { admin: "Admin", write: "Write", read: "Read", none: "No access" };

function RoleBadge({ role, compact }: { role: RoleOrNone; compact?: boolean }) {
  if (compact)
    return (
      <span
        className={cn(
          "inline-flex size-5 shrink-0 items-center justify-center rounded-md border border-transparent text-[10px] font-semibold",
          ROLE_STYLE[role],
        )}
        title={ROLE_LABEL[role]}
      >
        {role === "none" ? "–" : role[0].toUpperCase()}
      </span>
    );
  return <Badge className={cn("rounded-md", ROLE_STYLE[role])}>{ROLE_LABEL[role]}</Badge>;
}

function Avatar({ name, className }: { name: string; className?: string }) {
  const hue = [...name].reduce((h, c) => (h * 31 + c.charCodeAt(0)) % 360, 7);
  return (
    <span
      className={cn("inline-flex size-6 shrink-0 items-center justify-center rounded-full text-[11px] font-semibold text-white", className)}
      style={{ background: `oklch(0.62 0.14 ${hue})` }}
    >
      {name[0]?.toUpperCase()}
    </span>
  );
}

function Hint({ children, tip }: { children: React.ReactNode; tip: React.ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="inline-flex" />}>{children}</TooltipTrigger>
      <TooltipContent className="max-w-72">{tip}</TooltipContent>
    </Tooltip>
  );
}

function Marker({ kind }: { kind: "private" | "restricted" | "widened" | "files" | "error" }) {
  const spec = {
    private: { icon: Lock, label: "private", cls: "text-rose-600 dark:text-rose-400", tip: "Folder with inherit: false: inheritance is cut off." },
    restricted: { icon: Lock, label: "restricted", cls: "text-rose-600 dark:text-rose-400", tip: "files: override with inherit: false: the file is more restricted than its folder." },
    widened: { icon: Share2, label: "widened", cls: "text-amber-600 dark:text-amber-400", tip: "files: override: the file is shared more widely than its folder." },
    files: { icon: KeyRound, label: "files:", cls: "text-muted-foreground", tip: "This folder has per-file overrides." },
    error: { icon: TriangleAlert, label: "error", cls: "text-destructive", tip: "This folder's .permissions file has errors." },
  }[kind];
  const Icon = spec.icon;
  return (
    <Hint tip={spec.tip}>
      <span className={cn("inline-flex items-center gap-0.5 text-[11px] font-medium", spec.cls)}>
        <Icon className="size-3" />
        {spec.label}
      </span>
    </Hint>
  );
}

// Les marqueurs révèlent le contenu d'un .permissions : dans la vue d'un utilisateur,
// on ne les affiche que s'il peut lire ce fichier.
function NodeMarkers({ model, path, type, vis }: { model: RepoModel; path: string; type: EntryType; vis: VisMap }) {
  const canSee = (permPath: string) => !vis || vis.get(permPath)?.vis === "full";
  if (type === "dir") {
    const p = model.perms[path];
    if (!p || !canSee(p.path)) return null;
    return (
      <>
        {!p.folder.inherit && <Marker kind="private" />}
        {Object.keys(p.files).length > 0 && <Marker kind="files" />}
        {p.errors.length > 0 && <Marker kind="error" />}
      </>
    );
  }
  const parent = model.perms[parentDir(path)];
  const entry = parent?.files[baseName(path)];
  if (!entry || !canSee(parent.path)) return null;
  return <Marker kind={entry.inherit ? "widened" : "restricted"} />;
}

function EntryIcon({ path, type, open }: { path: string; type: EntryType; open?: boolean }) {
  if (type === "dir")
    return open ? <FolderOpen className="size-4 shrink-0 text-sky-600 dark:text-sky-400" /> : <Folder className="size-4 shrink-0 text-sky-600 dark:text-sky-400" />;
  if (baseName(path) === ".permissions") return <KeyRound className="size-4 shrink-0 text-amber-600 dark:text-amber-400" />;
  return <FileText className="size-4 shrink-0 text-muted-foreground" />;
}

/* ─────────────────────────────── explorateur ─────────────────────────────── */

export default function Explorer({
  model,
  sha,
  repo,
  initialPath,
  initialAs,
  initialView = "",
  currentUser = "",
}: {
  model: RepoModel;
  sha: string;
  repo: RepoInfo;
  initialPath: string;
  initialAs: string;
  /** "all": the admin view of the whole repository, when it isn't the default. */
  initialView?: string;
  /** The signed-in person's name in .org/users.yaml, or "" when they aren't in it. */
  currentUser?: string;
}) {
  const types = useMemo(() => new Map(model.entries.map((e) => [e.path, e.type])), [model]);
  const children = useMemo(() => {
    const map = new Map<string, Entry[]>();
    for (const e of model.entries) {
      if (e.path === "") continue;
      const p = parentDir(e.path);
      if (!map.has(p)) map.set(p, []);
      map.get(p)!.push(e);
    }
    for (const list of map.values())
      list.sort((a, b) => (a.type === b.type ? baseName(a.path).localeCompare(baseName(b.path)) : a.type === "dir" ? -1 : 1));
    return map;
  }, [model]);
  const users = useMemo(() => knownUsers(model), [model]);

  const [selected, setSelected] = useState(types.has(initialPath) ? initialPath : "");
  // "" is the admin view. Default to the signed-in person, so the tree shows what they can open.
  const me = users.includes(currentUser) ? currentUser : "";
  const [viewAs, setViewAs] = useState(users.includes(initialAs) ? initialAs : initialView === "all" ? "" : me);
  const [expanded, setExpanded] = useState<Set<string>>(() => {
    const s = new Set<string>([""]);
    let d = types.get(initialPath) === "dir" ? initialPath : parentDir(initialPath);
    while (d) {
      s.add(d);
      d = parentDir(d);
    }
    return s;
  });

  const vis = useMemo(() => (viewAs ? visibilityMap(model, viewAs) : null), [model, viewAs]);

  // Si l'utilisateur choisi ne voit pas le chemin sélectionné, on remonte au premier ancêtre visible.
  useEffect(() => {
    if (!vis) return;
    let p = selected;
    while (p && vis.get(p)?.vis === "hidden") p = parentDir(p);
    if (p !== selected) setSelected(p);
  }, [vis, selected]);

  useEffect(() => {
    const q = new URLSearchParams();
    if (selected) q.set("path", selected);
    if (viewAs && viewAs !== me) q.set("as", viewAs);
    if (!viewAs && me) q.set("view", "all");
    const qs = q.toString();
    window.history.replaceState(null, "", qs ? `?${qs}` : window.location.pathname);
  }, [selected, viewAs, me]);

  const select = (path: string) => {
    setSelected(path);
    if (types.get(path) === "dir") setExpanded((s) => new Set(s).add(path));
  };
  const toggle = (path: string) =>
    setExpanded((s) => {
      const n = new Set(s);
      if (n.has(path)) n.delete(path);
      else n.add(path);
      return n;
    });

  const viewItems = [
    { value: ADMIN_VIEW, label: "Admin view (whole repository)" },
    ...(me ? [{ value: me, label: `${me} (you)` }] : []),
    ...users.filter((u) => u !== me).map((u) => ({ value: u, label: u })),
  ];

  const renderTree = (dir: string, depth: number): React.ReactNode =>
    (children.get(dir) ?? []).map((e) => {
      const v = vis?.get(e.path);
      if (v?.vis === "hidden") return null;
      const isDir = e.type === "dir";
      const open = expanded.has(e.path);
      const isSel = selected === e.path;
      return (
        <div key={e.path}>
          <div
            role="treeitem"
            aria-selected={isSel}
            aria-expanded={isDir ? open : undefined}
            className={cn(
              "group flex h-8 cursor-pointer items-center gap-1.5 rounded-md pr-2 text-sm text-sidebar-foreground hover:bg-sidebar-accent",
              isSel && "bg-sidebar-accent font-medium",
              v?.vis === "traverse" && "text-muted-foreground italic",
            )}
            style={{ paddingLeft: 4 + depth * 14 }}
            onClick={() => select(e.path)}
          >
            <button
              type="button"
              aria-label={open ? "Collapse" : "Expand"}
              className={cn("flex size-4 shrink-0 items-center justify-center rounded text-muted-foreground", !isDir && "invisible")}
              onClick={(ev) => {
                ev.stopPropagation();
                toggle(e.path);
              }}
            >
              <ChevronRight className={cn("size-3.5 transition-transform", open && "rotate-90")} />
            </button>
            <EntryIcon path={e.path} type={e.type} open={open} />
            <span className="truncate">{baseName(e.path)}</span>
            <span className="flex items-center gap-1.5">
              <NodeMarkers model={model} path={e.path} type={e.type} vis={vis} />
            </span>
            <span className="ml-auto flex items-center">
              {v &&
                (v.vis === "traverse" ? (
                  <Hint tip="No rights on this folder: it only appears to lead to a shared file.">
                    <Badge variant="outline" className="h-5 rounded-md px-1.5 text-[10px] font-normal">
                      transit
                    </Badge>
                  </Hint>
                ) : (
                  <RoleBadge role={v.role} compact />
                ))}
            </span>
          </div>
          {isDir && open && renderTree(e.path, depth + 1)}
        </div>
      );
    });

  return (
    <div className="flex h-screen flex-col bg-background text-foreground">
      <header className="flex h-14 shrink-0 items-center gap-3 border-b px-4">
        <div className="flex items-center gap-2">
          <div className="flex size-7 items-center justify-center rounded-lg bg-primary text-primary-foreground">
            <ShieldCheck className="size-4" />
          </div>
          <span className="font-semibold tracking-tight">git-acl</span>
          <span className="hidden text-sm text-muted-foreground sm:inline">Permissions explorer</span>
        </div>
        <Separator orientation="vertical" className="mx-1 h-5" />
        <a
          href={`${repo.url}/tree/${sha}`}
          target="_blank"
          rel="noreferrer"
          className="flex items-center gap-1.5 text-sm text-muted-foreground transition-colors hover:text-foreground"
        >
          <GitBranch className="size-4" />
          {repo.owner}/{repo.name}
          <Badge variant="secondary" className="rounded-md font-mono text-[11px]">
            {sha.slice(0, 7)}
          </Badge>
        </a>
        <div className="ml-auto flex items-center gap-2">
          <Eye className="size-4 text-muted-foreground" />
          <span className="hidden text-sm text-muted-foreground md:inline">View as</span>
          <Select items={viewItems} value={viewAs || ADMIN_VIEW} onValueChange={(v) => setViewAs(!v || v === ADMIN_VIEW ? "" : String(v))}>
            <SelectTrigger className="min-w-60">
              <SelectValue />
            </SelectTrigger>
            <SelectContent alignItemWithTrigger={false} align="end" className="min-w-64">
              {viewItems.map((it) => (
                <SelectItem key={it.value} value={it.value}>
                  {it.value === ADMIN_VIEW ? <ShieldCheck className="size-4 text-muted-foreground" /> : <Avatar name={it.value} className="size-5 text-[10px]" />}
                  {it.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </header>

      <ViewBanner viewAs={viewAs} me={me} onReset={() => setViewAs(me)} />

      <div className="flex min-h-0 flex-1">
        <aside className="flex w-64 shrink-0 lg:w-80 flex-col border-r bg-sidebar">
          <ScrollArea className="min-h-0 flex-1">
            <div role="tree" className="p-2">
              <div
                role="treeitem"
                aria-selected={selected === ""}
                className={cn(
                  "flex h-8 cursor-pointer items-center gap-1.5 rounded-md px-1 pr-2 text-sm hover:bg-sidebar-accent",
                  selected === "" && "bg-sidebar-accent font-medium",
                )}
                onClick={() => select("")}
              >
                <span className="size-4" />
                <Package className="size-4 text-muted-foreground" />
                <span>{repo.name}</span>
                <NodeMarkers model={model} path="" type="dir" vis={vis} />
                <span className="ml-auto">{vis && <RoleBadge role={vis.get("")!.role} compact />}</span>
              </div>
              {renderTree("", 1)}
            </div>
          </ScrollArea>
          <Legend viewAs={viewAs} />
        </aside>

        <ScrollArea className="min-w-0 flex-1">
          <Details
            model={model}
            sha={sha}
            repo={repo}
            path={selected}
            type={types.get(selected) ?? "dir"}
            users={users}
            viewAs={viewAs}
            self={me}
            visRole={vis?.get(selected)}
            onSelect={select}
            onViewAs={setViewAs}
          />
        </ScrollArea>
      </div>
    </div>
  );
}

/** Makes it obvious when the page doesn't show the signed-in person's own access. */
function ViewBanner({ viewAs, me, onReset }: { viewAs: string; me: string; onReset: () => void }) {
  if (viewAs === me) return null;
  const admin = !viewAs;
  return (
    <div
      role="status"
      className={cn(
        "flex shrink-0 items-center gap-2 border-b px-4 py-2 text-sm",
        admin
          ? "border-violet-200 bg-violet-50 text-violet-900 dark:border-violet-500/30 dark:bg-violet-500/10 dark:text-violet-200"
          : "border-amber-200 bg-amber-50 text-amber-900 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200",
      )}
    >
      {admin ? <ShieldCheck className="size-4 shrink-0" /> : <Eye className="size-4 shrink-0" />}
      <span>
        {admin ? (
          <>
            <span className="font-medium">Admin view:</span> you see the whole repository, including paths that people can&apos;t open.
          </>
        ) : (
          <>
            You&apos;re viewing the repository as <span className="font-medium">{viewAs}</span>
            {me ? ", not as yourself" : ""}: the tree only shows what {viewAs} can open.
          </>
        )}
      </span>
      {me && (
        <button type="button" onClick={onReset} className="ml-auto shrink-0 rounded-md px-2 py-1 font-medium underline-offset-2 hover:underline">
          Back to my view
        </button>
      )}
    </div>
  );
}

function Legend({ viewAs }: { viewAs: string }) {
  return (
    <div className="space-y-2 border-t p-3 text-xs text-muted-foreground">
      {viewAs ? (
        <>
          <div className="flex items-center gap-2">
            <Avatar name={viewAs} className="size-5 text-[10px]" />
            <span>
              Git view of <span className="font-medium text-foreground">{viewAs}</span>: paths without rights are left out.
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
            {(["admin", "write", "read"] as const).map((r) => (
              <span key={r} className="flex items-center gap-1">
                <RoleBadge role={r} compact /> {ROLE_LABEL[r]}
              </span>
            ))}
          </div>
        </>
      ) : (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <Marker kind="private" />
          <Marker kind="restricted" />
          <Marker kind="widened" />
          <Marker kind="files" />
        </div>
      )}
    </div>
  );
}

/* ──────────────────────────────── détails ──────────────────────────────── */

function SourceLink({ href, children }: { href: string; children: React.ReactNode }) {
  return (
    <a
      href={href}
      target="_blank"
      rel="noreferrer"
      className="rounded bg-muted px-1.5 py-0.5 font-mono text-xs text-foreground transition-colors hover:bg-muted/70 hover:underline"
    >
      {children}
    </a>
  );
}

const STEP_ICON: Record<Step["kind"], { icon: typeof Plus; cls: string }> = {
  superadmin: { icon: ShieldCheck, cls: "bg-violet-100 text-violet-700 dark:bg-violet-500/20 dark:text-violet-300" },
  reset: { icon: RotateCcw, cls: "bg-rose-100 text-rose-700 dark:bg-rose-500/20 dark:text-rose-300" },
  grant: { icon: Plus, cls: "bg-emerald-100 text-emerald-700 dark:bg-emerald-500/20 dark:text-emerald-300" },
};

/* ─────────────────────────────── Access tab ─────────────────────────────── */

type PermChain = PermFile[];
type LinkFn = (file: string) => (line?: number) => string;

const ROLE_PLAIN: Record<Role, { label: string; desc: string }> = {
  admin: { label: "Full access", desc: "Read, edit, and manage access" },
  write: { label: "Can edit", desc: "Read and edit" },
  read: { label: "Can view", desc: "Read only" },
};

/** One level of rules that applies to the selected path: a folder's .permissions, or a files: entry. */
type Layer = { perm: PermFile; scope: Scope; where: string; own: boolean };

function dirLabel(dir: string, repoName: string) {
  return dir ? `${dir}/` : repoName;
}

/** Levels of rules that apply to `path`. `ownScope` replaces the folder's own rules (unsaved edits). */
function layersFor(model: RepoModel, repoName: string, path: string, type: EntryType, chain: PermChain, ownScope?: Scope): Layer[] {
  const layers: Layer[] = chain
    .filter((p) => !(ownScope && type === "dir" && p.dir === path))
    .map((p) => ({ perm: p, scope: p.folder, where: dirLabel(p.dir, repoName), own: type === "dir" && p.dir === path }));
  if (ownScope && type === "dir") {
    const perm = model.perms[path] ?? { dir: path, path: path ? `${path}/.permissions` : ".permissions", version: 2, folder: ownScope, files: {}, errors: [] };
    layers.push({ perm, scope: ownScope, where: dirLabel(path, repoName), own: true });
  }
  if (type === "file") {
    const perm = model.perms[parentDir(path)];
    const entry = perm?.files[baseName(path)];
    if (perm && entry) layers.push({ perm, scope: entry, where: baseName(path), own: true });
  }
  return layers;
}

/** The role label styled like a sharing-panel dropdown, read-only: it explains instead of opening a menu. */
function RoleSelectLabel({ role, note }: { role: Role; note?: string }) {
  return (
    <Hint
      tip={
        <>
          <span className="font-medium">{ROLE_PLAIN[role].label}</span>: {ROLE_PLAIN[role].desc}.
        </>
      }
    >
      <span className="inline-flex shrink-0 cursor-default items-center gap-1 rounded-md px-2 py-1 text-sm text-muted-foreground">
        {ROLE_PLAIN[role].label}
        {note && <span className="text-xs">· {note}</span>}
        <ChevronDown className="size-3.5 opacity-40" />
      </span>
    </Hint>
  );
}

const REMOVE = "__remove__";
const ROLE_ITEMS = [
  { value: "admin", label: "Full access" },
  { value: "write", label: "Can edit" },
  { value: "read", label: "Can view" },
  { value: REMOVE, label: "Remove" },
];

/** Editable role: Full access / Can edit / Can view, or Remove. */
function RoleSelect({ role, onChange }: { role: Role; onChange: (r: Role | null) => void }) {
  return (
    <Select items={ROLE_ITEMS} value={role} onValueChange={(v) => onChange(String(v) === REMOVE ? null : (v as Role))}>
      <SelectTrigger size="sm" className="shrink-0 border-transparent text-muted-foreground shadow-none hover:bg-muted hover:text-foreground">
        <SelectValue />
      </SelectTrigger>
      <SelectContent alignItemWithTrigger={false} align="end" className="min-w-56">
        {(["admin", "write", "read"] as const).map((r) => (
          <SelectItem key={r} value={r}>
            <span className="flex flex-col items-start">
              <span>{ROLE_PLAIN[r].label}</span>
              <span className="text-xs text-muted-foreground">{ROLE_PLAIN[r].desc}</span>
            </span>
          </SelectItem>
        ))}
        <SelectSeparator />
        <SelectItem value={REMOVE} className="text-destructive">
          Remove
        </SelectItem>
      </SelectContent>
    </Select>
  );
}

function PrincipalAvatar({ principal }: { principal: string }) {
  if (principal.startsWith("@"))
    return (
      <span className="inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground">
        {principal === "@all" ? <Globe className="size-4" /> : <Users className="size-4" />}
      </span>
    );
  return <Avatar name={principal} className="size-8 text-xs" />;
}

function groupLine(model: RepoModel, principal: string) {
  if (principal === "@all") return "Everyone signed in to the workspace";
  const members = model.org.groups[principal.slice(1)];
  if (!members) return "Unknown group: no file in .org/groups/";
  if (members.length === 0) return "Group · no members";
  const shown = members.slice(0, 4).join(", ");
  const more = members.length > 4 ? ` and ${members.length - 4} more` : "";
  return `Group · ${members.length} ${members.length === 1 ? "member" : "members"}: ${shown}${more}`;
}

const displayName = (principal: string) => (principal === "@all" ? "Everyone (@all)" : principal);

function AccessRow({
  avatar,
  name,
  sub,
  control,
  source,
  href,
  changed,
}: {
  avatar: React.ReactNode;
  name: React.ReactNode;
  sub?: React.ReactNode;
  control: React.ReactNode;
  source: React.ReactNode;
  href?: string;
  changed?: boolean;
}) {
  return (
    <li className={cn("flex items-center gap-3 rounded-lg px-2 py-2 hover:bg-muted/40", changed && "bg-amber-50/70 dark:bg-amber-500/10")}>
      {avatar}
      <div className="min-w-0 flex-1">
        <div className="truncate text-sm font-medium">{name}</div>
        {sub && <div className="truncate text-xs text-muted-foreground">{sub}</div>}
        <div className="truncate text-xs text-muted-foreground/80">
          {href ? (
            <a href={href} target="_blank" rel="noreferrer" className="hover:text-foreground hover:underline">
              {source}
            </a>
          ) : (
            source
          )}
        </div>
      </div>
      {control}
    </li>
  );
}

function Notice({
  icon: Icon,
  tone,
  title,
  children,
  action,
}: {
  icon: typeof Lock;
  tone: "rose" | "sky" | "amber" | "emerald";
  title: React.ReactNode;
  children?: React.ReactNode;
  action?: React.ReactNode;
}) {
  const cls = {
    rose: "border-rose-200 bg-rose-50 text-rose-900 dark:border-rose-500/30 dark:bg-rose-500/10 dark:text-rose-200",
    sky: "border-sky-200 bg-sky-50 text-sky-900 dark:border-sky-500/30 dark:bg-sky-500/10 dark:text-sky-200",
    amber: "border-amber-200 bg-amber-50 text-amber-900 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200",
    emerald: "border-emerald-200 bg-emerald-50 text-emerald-900 dark:border-emerald-500/30 dark:bg-emerald-500/10 dark:text-emerald-200",
  }[tone];
  return (
    <div className={cn("flex items-start gap-3 rounded-lg border px-3 py-2.5 text-sm", cls)}>
      <Icon className="mt-0.5 size-4 shrink-0" />
      <div className="min-w-0 flex-1 space-y-0.5">
        <div className="font-medium">{title}</div>
        {children && <div className="text-xs opacity-80">{children}</div>}
      </div>
      {action}
    </div>
  );
}

function SectionTitle({ children }: { children: React.ReactNode }) {
  return <h3 className="px-2 pt-2 pb-1 text-xs font-medium tracking-wide text-muted-foreground uppercase">{children}</h3>;
}

/** What the signed-in person can do with the access of the selected path. */
type EditMode =
  | { kind: "off"; hint?: React.ReactNode }
  | { kind: "blocked"; reason: React.ReactNode }
  | { kind: "on"; url: string; candidates: string[]; dropped: string[] };

type Draft = { inherit: boolean; grants: DesiredGrant[] };
type SaveError = { error: string; message: string };
type SaveResult = { commitSha: string; commitUrl: string; path: string };

const sameDraft = (a: Draft, b: Draft) =>
  a.inherit === b.inherit &&
  a.grants.length === b.grants.length &&
  a.grants.every((g) => b.grants.some((h) => h.principal === g.principal && h.role === g.role));

function AccessPanel({
  model,
  repo,
  path,
  type,
  chain,
  link,
  edit,
  onSelect,
  onSaved,
  onReload,
}: {
  model: RepoModel;
  repo: RepoInfo;
  path: string;
  type: EntryType;
  chain: PermChain;
  link: LinkFn;
  edit: EditMode;
  onSelect: (p: string) => void;
  onSaved: (r: SaveResult) => void;
  onReload: () => void;
}) {
  const ownPerm = type === "dir" ? model.perms[path] : undefined;
  const original: Draft = useMemo(
    () => ({
      inherit: ownPerm?.folder.inherit ?? true,
      grants: (ownPerm?.folder.grants ?? []).map((g) => ({ principal: g.principal, role: g.role })),
    }),
    [ownPerm],
  );
  const [draft, setDraft] = useState<Draft>(original);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<SaveError | null>(null);
  const editing = edit.kind === "on" && type === "dir";
  const dirty = editing && !sameDraft(draft, original);

  const ownScope: Scope | undefined = editing
    ? {
        inherit: draft.inherit,
        grants: draft.grants.map((g) => ({ ...g, line: ownPerm?.folder.grants.find((o) => o.principal === g.principal)?.line ?? 0 })),
      }
    : undefined;
  const layers = layersFor(model, repo.name, path, type, chain, ownScope);
  const here = type === "dir" ? "folder" : "file";

  // inherit: false resets everything above it: only the layers from the last cut down apply.
  let cut = -1;
  layers.forEach((l, i) => {
    if (!l.scope.inherit) cut = i;
  });
  const effective = layers.slice(Math.max(cut, 0));

  // Inherited rows: one per principal, its highest role, attributed to the deepest level that gives it.
  const inheritedMap = new Map<string, { principal: string; role: Role; layer: Layer; line: number }>();
  for (const layer of effective.filter((l) => !l.own))
    for (const g of layer.scope.grants) {
      const prev = inheritedMap.get(g.principal);
      if (!prev || RANK[g.role] >= RANK[prev.role]) inheritedMap.set(g.principal, { principal: g.principal, role: g.role, layer, line: g.line });
    }
  const byRole = (a: { principal: string; role: Role }, b: { principal: string; role: Role }) =>
    RANK[b.role] - RANK[a.role] || Number(b.principal.startsWith("@")) - Number(a.principal.startsWith("@")) || a.principal.localeCompare(b.principal);
  const inherited = [...inheritedMap.values()].sort(byRole);
  const ownLayer = layers.find((l) => l.own);
  const ownRows = ownLayer
    ? (editing ? [...ownLayer.scope.grants] : [...ownLayer.scope.grants].sort(byRole)).map((g) => ({ principal: g.principal, role: g.role, line: g.line }))
    : [];

  // push_mode: the deepest level that sets it wins (same rule as resolve()).
  let push: { mode: string; layer: Layer } | null = null;
  for (const l of layers) if (l.scope.pushMode) push = { mode: l.scope.pushMode, layer: l };

  const cutLayer = cut >= 0 ? layers[cut] : null;
  const overrides = ownPerm ? Object.entries(ownPerm.files) : [];
  const errors = [...new Set(chain.flatMap((p) => p.errors))];
  const permPath = ownLayer?.perm.path ?? (path ? `${path}/.permissions` : ".permissions");

  const setRole = (principal: string, role: Role | null) => {
    setSaveError(null);
    setDraft((d) => ({
      ...d,
      grants: role === null ? d.grants.filter((g) => g.principal !== principal) : d.grants.map((g) => (g.principal === principal ? { ...g, role } : g)),
    }));
  };
  const addPrincipal = (principal: string) => {
    setSaveError(null);
    setDraft((d) => (d.grants.some((g) => g.principal === principal) ? d : { ...d, grants: [...d.grants, { principal, role: "read" }] }));
  };

  const save = async () => {
    if (edit.kind !== "on") return;
    setSaving(true);
    setSaveError(null);
    try {
      const res = await fetch(edit.url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ dir: path, baseText: ownPerm?.text ?? null, inherit: draft.inherit, grants: draft.grants }),
      });
      const body = (await res.json().catch(() => null)) as (SaveResult & SaveError) | null;
      if (res.ok && body?.commitSha) onSaved(body);
      else setSaveError({ error: body?.error ?? "unavailable", message: body?.message ?? `The server answered ${res.status}. Your changes are still here: try again.` });
    } catch {
      setSaveError({ error: "unavailable", message: "Couldn't reach GitFacet. Check your connection; your changes are still here." });
    } finally {
      setSaving(false);
    }
  };

  const candidates =
    edit.kind === "on" ? edit.candidates.filter((c) => !draft.grants.some((g) => g.principal === c)) : [];

  return (
    <div className="space-y-4">
      {(cutLayer || push?.mode === "pr" || errors.length > 0 || edit.kind === "blocked") && (
        <div className="space-y-2">
          {edit.kind === "blocked" && (
            <Notice icon={Lock} tone="amber" title="Editing is unavailable">
              {edit.reason}
            </Notice>
          )}
          {cutLayer &&
            (cutLayer.own ? (
              <Notice icon={Lock} tone="rose" title="Only people listed here have access">
                This {here} doesn&apos;t inherit access from its parent folders (inherit: false). Super-admins keep full access.
              </Notice>
            ) : (
              <Notice icon={Lock} tone="rose" title={`Restricted at ${cutLayer.where}`}>
                {cutLayer.where} doesn&apos;t inherit access from above (inherit: false): only people listed there or below have access.
              </Notice>
            ))}
          {push?.mode === "pr" && !editing && (
            <Notice icon={GitPullRequest} tone="sky" title="Changes go through a pull request">
              People who can edit can&apos;t push directly; they open a pull request (push_mode: pr, set on {push.layer.where}).
            </Notice>
          )}
          {errors.map((e) => (
            <Notice key={e} icon={TriangleAlert} tone="amber" title="Error in a .permissions file">
              {e}
            </Notice>
          ))}
        </div>
      )}

      <div>
        <SectionTitle>Set on this {here}</SectionTitle>
        {ownRows.length ? (
          <ul>
            {ownRows.map((r) => {
              const before = original.grants.find((g) => g.principal === r.principal);
              const isNew = editing && !before;
              return (
                <AccessRow
                  key={r.principal}
                  avatar={<PrincipalAvatar principal={r.principal} />}
                  name={displayName(r.principal)}
                  sub={r.principal.startsWith("@") ? groupLine(model, r.principal) : undefined}
                  control={editing ? <RoleSelect role={r.role} onChange={(role) => setRole(r.principal, role)} /> : <RoleSelectLabel role={r.role} />}
                  source={isNew ? "Added · not saved yet" : `Set on this ${here} · ${ownLayer!.perm.path}`}
                  href={isNew ? undefined : link(ownLayer!.perm.path)(r.line)}
                  changed={editing && (isNew || before?.role !== r.role)}
                />
              );
            })}
          </ul>
        ) : (
          <p className="px-2 py-1 text-sm text-muted-foreground">
            {ownLayer ? `No one is added on this ${here} itself.` : `No access is set on this ${here}: everything below comes from its parent folders.`}
          </p>
        )}
        {editing && (
          <div className="mt-1 flex flex-wrap items-center gap-2 px-2">
            <Select
              items={candidates.map((c) => ({ value: c, label: displayName(c) }))}
              value={null}
              onValueChange={(v) => v && addPrincipal(String(v))}
            >
              <SelectTrigger size="sm" className="min-w-56" disabled={candidates.length === 0}>
                <span className="flex items-center gap-1.5 text-muted-foreground">
                  <Plus className="size-3.5" /> Add people or groups
                </span>
              </SelectTrigger>
              <SelectContent alignItemWithTrigger={false} className="max-h-72 min-w-64">
                {candidates.map((c) => (
                  <SelectItem key={c} value={c}>
                    {c.startsWith("@") ? <Users className="size-4 text-muted-foreground" /> : <Avatar name={c} className="size-5 text-[10px]" />}
                    {displayName(c)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            {path !== "" && (
              <label className="ml-auto flex cursor-pointer items-center gap-2 text-sm text-muted-foreground">
                <input
                  type="checkbox"
                  className="size-4 accent-foreground"
                  checked={draft.inherit}
                  onChange={(e) => {
                    setSaveError(null);
                    setDraft((d) => ({ ...d, inherit: e.target.checked }));
                  }}
                />
                Inherit access from parent folders
              </label>
            )}
          </div>
        )}
      </div>

      {inherited.length > 0 && (
        <div>
          <SectionTitle>Inherited</SectionTitle>
          <ul>
            {inherited.map((r) => (
              <AccessRow
                key={r.principal}
                avatar={<PrincipalAvatar principal={r.principal} />}
                name={displayName(r.principal)}
                sub={r.principal.startsWith("@") ? groupLine(model, r.principal) : undefined}
                control={<RoleSelectLabel role={r.role} />}
                source={`Inherited from ${r.layer.where}`}
                href={link(r.layer.perm.path)(r.line)}
              />
            ))}
          </ul>
          {editing && (
            <p className="px-2 pt-1 text-xs text-muted-foreground">
              Inherited access is changed on the folder it comes from. To take it away here, untick &ldquo;Inherit access from parent folders&rdquo;.
            </p>
          )}
        </div>
      )}

      {model.org.admins.length > 0 && (
        <div>
          <SectionTitle>Super-admins</SectionTitle>
          <ul>
            {model.org.admins.map((a) => (
              <AccessRow
                key={a}
                avatar={<PrincipalAvatar principal={a} />}
                name={a}
                control={<RoleSelectLabel role="admin" />}
                source="Super-admin: full access everywhere (.org/users.yaml)"
                href={link(".org/users.yaml")()}
              />
            ))}
          </ul>
        </div>
      )}

      {overrides.length > 0 && ownPerm && (
        <div>
          <SectionTitle>Files with their own access</SectionTitle>
          <ul>
            {overrides.map(([name, scope]) => {
              const full = path ? `${path}/${name}` : name;
              return (
                <li key={name}>
                  <button
                    type="button"
                    onClick={() => onSelect(full)}
                    className="flex w-full items-center gap-3 rounded-lg px-2 py-2 text-left hover:bg-muted/40"
                  >
                    <span className="inline-flex size-8 shrink-0 items-center justify-center rounded-lg border">
                      <FileText className="size-4 text-muted-foreground" />
                    </span>
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-sm font-medium">{name}</span>
                      <span className="block truncate text-xs text-muted-foreground">
                        {[
                          !scope.inherit ? "Only people listed on the file have access" : scope.grants.length ? "Shared with more people than this folder" : null,
                          scope.pushMode === "pr" ? "changes via pull request" : null,
                        ]
                          .filter(Boolean)
                          .join(" · ") || "Has its own entry in files:"}
                      </span>
                    </span>
                    <ChevronRight className="size-4 text-muted-foreground" />
                  </button>
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {edit.kind === "off" && edit.hint && <p className="px-2 text-xs text-muted-foreground">{edit.hint}</p>}

      {editing && (dirty || saveError) && (
        <div className="sticky bottom-0 space-y-2 rounded-lg border bg-background/95 p-3 shadow-sm backdrop-blur">
          {saveError && (
            <Notice
              icon={TriangleAlert}
              tone="rose"
              title={
                {
                  conflict: "Someone else changed this folder's access",
                  moved: "main kept changing while saving",
                  protected: "main is protected",
                  no_write: "GitFacet can't write to this repository",
                  forbidden: "You can't change this folder's access",
                  invalid: "This change isn't valid",
                  unsupported: "This file can't be edited here",
                  no_changes: "Nothing to save",
                }[saveError.error] ?? "Couldn't save"
              }
              action={
                saveError.error === "conflict" ? (
                  <button type="button" onClick={onReload} className="shrink-0 rounded-md border bg-background px-2 py-1 text-xs font-medium hover:bg-muted">
                    Reload
                  </button>
                ) : undefined
              }
            >
              {saveError.message}
            </Notice>
          )}
          {dirty && (
            <div className="flex flex-wrap items-center gap-2 text-sm">
              <span className="text-muted-foreground">
                Unsaved changes to <span className="font-mono text-foreground">{permPath}</span>
                {edit.kind === "on" && edit.dropped.length > 0 && (
                  <>
                    . Saving also removes {edit.dropped.join(", ")}, which {edit.dropped.length === 1 ? "has" : "have"} no effect any more.
                  </>
                )}
              </span>
              <span className="ml-auto flex gap-2">
                <button
                  type="button"
                  disabled={saving}
                  onClick={() => {
                    setDraft(original);
                    setSaveError(null);
                  }}
                  className="rounded-md border px-3 py-1.5 text-sm font-medium hover:bg-muted disabled:opacity-50"
                >
                  Discard
                </button>
                <button
                  type="button"
                  disabled={saving}
                  onClick={save}
                  className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-60"
                >
                  {saving && <Loader2 className="size-3.5 animate-spin" />}
                  {saving ? "Saving…" : saveError && (saveError.error === "unavailable" || saveError.error === "moved") ? "Try again" : "Save"}
                </button>
              </span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** Whether the signed-in person can edit the access of `path` here, and why not. */
function editMode(
  model: RepoModel,
  repo: RepoInfo,
  path: string,
  type: EntryType,
  users: string[],
  viewAs: string,
  self: string,
  onViewAs: (u: string) => void,
  onSelect: (p: string) => void,
): EditMode {
  if (!self || path === ".org" || path.startsWith(".org/")) return { kind: "off" };
  const dir = type === "dir" ? path : parentDir(path);
  const isAdmin = resolve(model, self, dir, "dir").role === "admin";
  if (!isAdmin) return { kind: "off", hint: `Only people with Full access on ${dir ? `${dir}/` : "the repository root"} can change who has access.` };
  if (type === "file")
    return {
      kind: "off",
      hint: (
        <>
          Access is set per folder.{" "}
          <button type="button" className="font-medium text-foreground underline-offset-2 hover:underline" onClick={() => onSelect(dir)}>
            Edit it on {dir ? `${dir}/` : repo.name}
          </button>
        </>
      ),
    };
  if (viewAs !== self)
    return {
      kind: "blocked",
      reason: (
        <>
          You&apos;re seeing this page {viewAs ? `as ${viewAs}` : "in the admin view"}.{" "}
          <button type="button" className="font-medium underline underline-offset-2" onClick={() => onViewAs(self)}>
            Switch back to your view
          </button>{" "}
          to change access.
        </>
      ),
    };
  if (!repo.permissionsUrl) return { kind: "blocked", reason: "Saving isn't available for this repository." };
  const text = model.perms[path]?.text;
  const blocked = blockedReason(text);
  if (blocked) return { kind: "blocked", reason: blocked };
  const groups = Object.keys(model.org.groups).filter((g) => g !== "all").sort().map((g) => `@${g}`);
  return { kind: "on", url: repo.permissionsUrl, candidates: ["@all", ...groups, ...users], dropped: droppedKeys(text) };
}

/* ──────────────────────────────── YAML tab ──────────────────────────────── */

const YAML_ROLE_CLS: Record<string, string> = {
  admin: "font-semibold text-violet-700 dark:text-violet-300",
  write: "font-semibold text-emerald-700 dark:text-emerald-300",
  read: "font-semibold text-sky-700 dark:text-sky-300",
};

function YamlValue({ text }: { text: string }) {
  const v = text.trim();
  if (!v) return <>{text}</>;
  let cls = "text-foreground";
  if (YAML_ROLE_CLS[v]) cls = YAML_ROLE_CLS[v];
  else if (/^(true|false|null)$/.test(v)) cls = "text-amber-700 dark:text-amber-300";
  else if (/^-?\d+(\.\d+)?$/.test(v)) cls = "text-violet-700 dark:text-violet-300";
  else if (/^["'].*["']$/.test(v)) cls = "text-emerald-700 dark:text-emerald-300";
  return <span className={cls}>{text}</span>;
}

/** Highlights one line of the simple YAML used by .permissions files: keys, scalars, list items, comments. */
function YamlLine({ line }: { line: string }) {
  if (/^\s*(#.*)?$/.test(line)) return <span className="text-muted-foreground italic">{line}</span>;
  const commentAt = line.search(/\s#/);
  const body = commentAt >= 0 ? line.slice(0, commentAt) : line;
  const comment = commentAt >= 0 ? line.slice(commentAt) : "";
  const kv = body.match(/^(\s*)(-\s+)?("(?:[^"\\]|\\.)*"|'[^']*'|[^\s:#][^:]*?)(:)(\s.*|$)/);
  let main: React.ReactNode;
  if (kv) {
    const [, indent, dash = "", key, colon, rest] = kv;
    main = (
      <>
        {indent}
        {dash && <span className="text-muted-foreground">{dash}</span>}
        <span className={key.includes("@") ? "text-pink-700 dark:text-pink-300" : "text-sky-800 dark:text-sky-300"}>{key}</span>
        <span className="text-muted-foreground">{colon}</span>
        <YamlValue text={rest} />
      </>
    );
  } else {
    const li = body.match(/^(\s*)(-\s+)(.*)$/);
    main = li ? (
      <>
        {li[1]}
        <span className="text-muted-foreground">{li[2]}</span>
        <YamlValue text={li[3]} />
      </>
    ) : (
      <YamlValue text={body} />
    );
  }
  return (
    <>
      {main}
      {comment && <span className="text-muted-foreground italic">{comment}</span>}
    </>
  );
}

/** Lines of the files["name"] block: its key line and the more indented lines under it. */
function blockLines(lines: string[], keyLine?: number): Set<number> {
  const out = new Set<number>();
  if (!keyLine) return out;
  const indent = (l: string) => l.length - l.trimStart().length;
  const base = indent(lines[keyLine - 1] ?? "");
  out.add(keyLine);
  for (let n = keyLine + 1; n <= lines.length; n++) {
    const l = lines[n - 1];
    if (l.trim() && indent(l) <= base) break;
    out.add(n);
  }
  while (out.size > 1 && !lines[Math.max(...out) - 1].trim()) out.delete(Math.max(...out));
  return out;
}

function YamlPanel({ path, type, chain, link }: { path: string; type: EntryType; chain: PermChain; link: LinkFn }) {
  if (chain.length === 0) return <p className="text-sm text-muted-foreground">No .permissions file applies to this path.</p>;
  let cut = -1;
  chain.forEach((p, i) => {
    if (!p.folder.inherit) cut = i;
  });
  const own = type === "file" ? chain[chain.length - 1] : undefined;
  const fileEntry = own?.files[baseName(path)];
  if (fileEntry && !fileEntry.inherit) cut = chain.length - 1; // the file entry cuts every level above its own .permissions

  return (
    <div className="space-y-4">
      <p className="text-sm text-muted-foreground">
        Read from the root down to {path ? baseName(path) : "the root"}; deeper files add to the ones above. Click a line number to open it on GitHub.
      </p>
      {chain.map((p, i) => {
        const lines = (p.text ?? "").replace(/\n$/, "").split("\n");
        const highlight = p === own ? blockLines(lines, fileEntry?.line) : new Set<number>();
        const skipped = i < cut;
        return (
          <div key={p.path} className={cn("overflow-hidden rounded-lg border", skipped && "opacity-60")}>
            <div className="flex items-center gap-2 border-b bg-muted/40 px-3 py-2">
              <KeyRound className="size-4 text-amber-600 dark:text-amber-400" />
              <span className="font-mono text-sm">{p.path}</span>
              {skipped && (
                <Badge variant="outline" className="rounded-md font-normal">
                  Not applied: inherit: false below
                </Badge>
              )}
              <a
                href={link(p.path)()}
                target="_blank"
                rel="noreferrer"
                className="ml-auto inline-flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground hover:underline"
              >
                Open on GitHub <ExternalLink className="size-3" />
              </a>
            </div>
            {p.text === undefined ? (
              <p className="px-3 py-2 text-sm text-muted-foreground">Source unavailable.</p>
            ) : (
              <pre className="overflow-x-auto py-2 font-mono text-[12.5px] leading-relaxed">
                {lines.map((l, n) => (
                  <div key={n} className={cn("flex pr-4", highlight.has(n + 1) && "bg-amber-100/70 dark:bg-amber-500/15")}>
                    <a
                      href={link(p.path)(n + 1)}
                      target="_blank"
                      rel="noreferrer"
                      className="w-10 shrink-0 pr-3 text-right text-muted-foreground/60 select-none hover:text-foreground hover:underline"
                    >
                      {n + 1}
                    </a>
                    <code className="whitespace-pre">
                      <YamlLine line={l} />
                    </code>
                  </div>
                ))}
              </pre>
            )}
            {p.errors.map((e) => (
              <div key={e} className="flex items-center gap-1.5 border-t px-3 py-2 text-sm text-destructive">
                <TriangleAlert className="size-4" /> {e}
              </div>
            ))}
          </div>
        );
      })}
    </div>
  );
}

function Details({
  model,
  sha,
  repo,
  path,
  type,
  users,
  viewAs,
  self,
  visRole,
  onSelect,
  onViewAs,
}: {
  model: RepoModel;
  sha: string;
  repo: RepoInfo;
  path: string;
  type: EntryType;
  users: string[];
  viewAs: string;
  /** The signed-in person's name in .org/users.yaml, or "". */
  self: string;
  visRole?: { role: RoleOrNone; vis: string };
  onSelect: (p: string) => void;
  onViewAs: (u: string) => void;
}) {
  const blob = (file: string) => (line?: number) => `${repo.url}/blob/${sha}/${file}${line ? `#L${line}` : ""}`;
  const chain = dirChain(path, type)
    .map((d) => model.perms[d])
    .filter((p): p is NonNullable<typeof p> => Boolean(p));
  const audience = users
    .map((u) => ({ user: u, ...resolve(model, u, path, type) }))
    .sort((a, b) => RANK[b.role] - RANK[a.role] || a.user.localeCompare(b.user));
  const me = viewAs ? resolve(model, viewAs, path, type) : null;
  const canRead = !viewAs || (visRole?.role ?? "none") !== "none";
  const parts = path ? path.split("/") : [];
  const withAccess = audience.filter((a) => a.role !== "none").length;

  const router = useRouter();
  const [saved, setSaved] = useState<SaveResult | null>(null);
  useEffect(() => setSaved((s) => (s && s.path === (path ? `${path}/.permissions` : ".permissions") ? s : null)), [path]);
  const edit = editMode(model, repo, path, type, users, viewAs, self, onViewAs, onSelect);

  return (
    <div className="mx-auto max-w-4xl space-y-6 px-8 py-6">
      <div className="space-y-2">
        <Breadcrumb>
          <BreadcrumbList>
            <BreadcrumbItem>
              {parts.length ? (
                <BreadcrumbLink className="cursor-pointer" onClick={() => onSelect("")}>
                  {repo.name}
                </BreadcrumbLink>
              ) : (
                <BreadcrumbPage>{repo.name}</BreadcrumbPage>
              )}
            </BreadcrumbItem>
            {parts.map((part, i) => {
              const p = parts.slice(0, i + 1).join("/");
              return (
                <span key={p} className="contents">
                  <BreadcrumbSeparator />
                  <BreadcrumbItem>
                    {i === parts.length - 1 ? (
                      <BreadcrumbPage>{part}</BreadcrumbPage>
                    ) : (
                      <BreadcrumbLink className="cursor-pointer" onClick={() => onSelect(p)}>
                        {part}
                      </BreadcrumbLink>
                    )}
                  </BreadcrumbItem>
                </span>
              );
            })}
          </BreadcrumbList>
        </Breadcrumb>
        <div className="flex items-center gap-3">
          <div className="flex size-10 items-center justify-center rounded-xl border bg-muted/40">
            {path ? <EntryIcon path={path} type={type} /> : <Package className="size-4 text-muted-foreground" />}
          </div>
          <div>
            <h1 className="text-xl font-semibold tracking-tight">{path ? baseName(path) : `${repo.owner}/${repo.name}`}</h1>
            <p className="text-sm text-muted-foreground">
              {type === "dir" ? "Folder" : "File"} · {withAccess} of {users.length} {users.length === 1 ? "person has" : "people have"} access
            </p>
          </div>
        </div>
      </div>

      {me && (
        <Card>
          <CardHeader>
            <CardTitle className="flex items-center gap-2">
              <Avatar name={viewAs} /> {viewAs}&apos;s access
              <span className="ml-auto">
                <RoleBadge role={me.role} />
              </span>
            </CardTitle>
            <CardDescription>
              {visRole?.vis === "traverse"
                ? `Folder shown in transit: ${viewAs} has no rights on it, but can see a shared file inside.`
                : "Every rule applied, from the root down to this path (same as git-acl explain)."}
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <ol className="space-y-2.5">
              {me.steps.length === 0 && <li className="text-sm text-muted-foreground">No rule gives {viewAs} access.</li>}
              {me.steps.map((s, i) => {
                const { icon: Icon, cls } = STEP_ICON[s.kind];
                return (
                  <li key={i} className="flex items-start gap-3 text-sm">
                    <span className={cn("mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-full", cls)}>
                      <Icon className="size-3" />
                    </span>
                    <span className="flex flex-wrap items-center gap-2">
                      <SourceLink href={blob(s.source)(s.line)}>
                        {s.source}
                        {s.line ? `:${s.line}` : ""}
                      </SourceLink>
                      <span>{s.text}</span>
                    </span>
                  </li>
                );
              })}
            </ol>
            <Separator />
            <div className="flex flex-wrap gap-2 text-xs">
              <Badge variant="outline" className="rounded-md">
                {me.pushMode === "pr" && <GitPullRequest />}push_mode: {me.pushMode}
              </Badge>
              <Badge variant="outline" className="rounded-md">
                history_on_grant: {me.historyOnGrant}
              </Badge>
            </div>
          </CardContent>
        </Card>
      )}

      <Card>
        <Tabs defaultValue="access" className="gap-4">
          <CardHeader className="flex flex-wrap items-center justify-between gap-3">
            <div className="space-y-1">
              <CardTitle>Permissions</CardTitle>
              <CardDescription>
                Who can open {path ? baseName(path) : "this repository"}, and the .permissions files that decide it.
              </CardDescription>
            </div>
            <TabsList>
              <TabsTrigger value="access">
                <Users /> Access
              </TabsTrigger>
              <TabsTrigger value="yaml">
                <FileCode /> YAML
              </TabsTrigger>
            </TabsList>
          </CardHeader>
          <CardContent>
            <TabsContent value="access">
              {saved && (
                <div className="mb-4">
                  <Notice
                    icon={CircleCheck}
                    tone="emerald"
                    title={`Saved to ${saved.path}`}
                    action={
                      saved.commitUrl ? (
                        <a href={saved.commitUrl} target="_blank" rel="noreferrer" className="shrink-0 font-mono text-xs hover:underline">
                          {saved.commitSha.slice(0, 7)}
                        </a>
                      ) : undefined
                    }
                  >
                    Committed and pushed to main. Clones pick up the new access on their next fetch.
                  </Notice>
                </div>
              )}
              <AccessPanel
                key={`${sha}:${path}`}
                model={model}
                repo={repo}
                path={path}
                type={type}
                chain={chain}
                link={blob}
                edit={edit}
                onSelect={onSelect}
                onSaved={(r) => {
                  setSaved(r);
                  router.refresh();
                }}
                onReload={() => router.refresh()}
              />
            </TabsContent>
            <TabsContent value="yaml">
              <YamlPanel path={path} type={type} chain={chain} link={blob} />
            </TabsContent>
          </CardContent>
        </Tabs>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Who has access</CardTitle>
          <CardDescription>Click a row to see the repository through that person&apos;s eyes.</CardDescription>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead className="w-40">Person</TableHead>
                <TableHead className="w-32">Role</TableHead>
                <TableHead>Deciding rule</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {audience.map((a) => {
                const decisive = a.steps[0]?.kind === "superadmin" ? a.steps[0] : a.steps[a.steps.length - 1];
                return (
                  <TableRow
                    key={a.user}
                    data-state={a.user === viewAs ? "selected" : undefined}
                    className={cn("cursor-pointer", a.role === "none" && "text-muted-foreground")}
                    onClick={() => onViewAs(a.user)}
                  >
                    <TableCell>
                      <span className="flex items-center gap-2 font-medium">
                        <Avatar name={a.user} /> {a.user}
                      </span>
                    </TableCell>
                    <TableCell>
                      <span className="flex items-center gap-1.5">
                        <RoleBadge role={a.role} />
                        {a.role !== "none" && a.pushMode === "pr" && (
                          <Hint tip="push_mode: pr: changes go through a pull request.">
                            <GitPullRequest className="size-3.5 text-muted-foreground" />
                          </Hint>
                        )}
                      </span>
                    </TableCell>
                    <TableCell className="max-w-0 truncate text-muted-foreground">{decisive ? decisive.text : "No rule"}</TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      {type === "file" && canRead && <FilePreview
          url={
            repo.rawBase
              ? `${repo.rawBase}?${new URLSearchParams({ sha, path })}`
              : `https://raw.githubusercontent.com/${repo.owner}/${repo.name}/${sha}/${path}`
          }
        />}
    </div>
  );
}

function FilePreview({ url }: { url: string }) {
  const [text, setText] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    setText(null);
    fetch(url)
      .then((r) => (r.ok ? r.text() : `Error ${r.status}`))
      .then((t) => alive && setText(t))
      .catch((e) => alive && setText(String(e)));
    return () => {
      alive = false;
    };
  }, [url]);
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <FileText className="size-4 text-muted-foreground" /> Contenu
        </CardTitle>
      </CardHeader>
      <CardContent>
        <pre className="max-h-[28rem] overflow-auto rounded-lg bg-muted/50 p-4 font-mono text-[12.5px] leading-relaxed whitespace-pre-wrap">
          {text ?? "Chargement…"}
        </pre>
      </CardContent>
    </Card>
  );
}
