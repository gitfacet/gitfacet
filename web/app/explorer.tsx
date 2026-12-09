"use client";

import { useEffect, useMemo, useState } from "react";
import {
  ChevronRight,
  Eye,
  FileText,
  Folder,
  FolderOpen,
  GitBranch,
  GitPullRequest,
  KeyRound,
  Lock,
  Package,
  Plus,
  RotateCcw,
  ShieldCheck,
  Share2,
  TriangleAlert,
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
  type RepoModel,
  type RoleOrNone,
  type Scope,
  type Step,
} from "../lib/acl.ts";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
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
type RepoInfo = { owner: string; name: string; url: string; rawBase?: string };
type VisMap = ReturnType<typeof visibilityMap> | null;

const ADMIN_VIEW = "__admin__";

/* ─────────────────────────── petits composants ─────────────────────────── */

const ROLE_STYLE: Record<RoleOrNone, string> = {
  admin: "bg-violet-600 text-white dark:bg-violet-500",
  write: "bg-emerald-600 text-white dark:bg-emerald-500",
  read: "bg-sky-600 text-white dark:bg-sky-500",
  none: "border-border bg-transparent text-muted-foreground",
};
const ROLE_LABEL: Record<RoleOrNone, string> = { admin: "Admin", write: "Écriture", read: "Lecture", none: "Aucun accès" };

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
    private: { icon: Lock, label: "privé", cls: "text-rose-600 dark:text-rose-400", tip: "Dossier en inherit: false : l'héritage est coupé." },
    restricted: { icon: Lock, label: "restreint", cls: "text-rose-600 dark:text-rose-400", tip: "Surcharge files: en inherit: false : le fichier est plus restreint que son dossier." },
    widened: { icon: Share2, label: "élargi", cls: "text-amber-600 dark:text-amber-400", tip: "Surcharge files: : le fichier est partagé plus largement que son dossier." },
    files: { icon: KeyRound, label: "files:", cls: "text-muted-foreground", tip: "Ce dossier contient des surcharges par fichier." },
    error: { icon: TriangleAlert, label: "erreur", cls: "text-destructive", tip: "Le .permissions de ce dossier contient des erreurs." },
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
}: {
  model: RepoModel;
  sha: string;
  repo: RepoInfo;
  initialPath: string;
  initialAs: string;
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
  const [viewAs, setViewAs] = useState(users.includes(initialAs) ? initialAs : "");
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
    if (viewAs) q.set("as", viewAs);
    const qs = q.toString();
    window.history.replaceState(null, "", qs ? `?${qs}` : window.location.pathname);
  }, [selected, viewAs]);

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

  const viewItems = [{ value: ADMIN_VIEW, label: "Vue admin (tout le dépôt)" }, ...users.map((u) => ({ value: u, label: u }))];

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
              aria-label={open ? "Replier" : "Déplier"}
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
                  <Hint tip="Aucun droit sur ce dossier : il n'apparaît que pour mener à un fichier partagé.">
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
          <span className="hidden text-sm text-muted-foreground sm:inline">Explorateur de permissions</span>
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
          <span className="hidden text-sm text-muted-foreground md:inline">Voir en tant que</span>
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
            visRole={vis?.get(selected)}
            onSelect={select}
            onViewAs={setViewAs}
          />
        </ScrollArea>
      </div>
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
              Vue Git de <span className="font-medium text-foreground">{viewAs}</span> : les chemins sans droit sont absents.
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

function ScopeBlock({
  title,
  scope,
  link,
  errors,
  last,
}: {
  title: React.ReactNode;
  scope: Scope;
  link: (line?: number) => string;
  errors?: string[];
  last?: boolean;
}) {
  return (
    <div className="relative pl-7">
      {!last && <span className="absolute top-7 bottom-0 left-[11px] w-px bg-border" />}
      <span
        className={cn(
          "absolute top-1 left-0 flex size-6 items-center justify-center rounded-full border bg-background",
          !scope.inherit && "border-rose-300 text-rose-600 dark:border-rose-500/50 dark:text-rose-400",
        )}
      >
        {scope.inherit ? <KeyRound className="size-3.5 text-muted-foreground" /> : <Lock className="size-3.5" />}
      </span>
      <div className="pb-5">
        <div className="flex flex-wrap items-center gap-2">
          <a href={link(scope.line)} target="_blank" rel="noreferrer" className="font-mono text-sm hover:underline">
            {title}
          </a>
          {!scope.inherit && (
            <a href={link(scope.inheritLine)} target="_blank" rel="noreferrer">
              <Badge variant="destructive" className="rounded-md">
                inherit: false
              </Badge>
            </a>
          )}
          {scope.pushMode && (
            <Badge variant="outline" className="rounded-md">
              {scope.pushMode === "pr" && <GitPullRequest />}push_mode: {scope.pushMode}
            </Badge>
          )}
          {scope.historyOnGrant && (
            <Badge variant="outline" className="rounded-md">
              history_on_grant: {scope.historyOnGrant}
            </Badge>
          )}
        </div>
        <div className="mt-2 flex flex-wrap gap-1.5">
          {scope.grants.length === 0 && <span className="text-sm text-muted-foreground">Aucun grant à ce niveau.</span>}
          {scope.grants.map((g) => (
            <a
              key={g.principal}
              href={link(g.line)}
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center gap-2 rounded-md border py-1 pr-1 pl-2 text-sm transition-colors hover:bg-muted"
            >
              {g.principal.startsWith("@") ? (
                <span className="font-medium">{g.principal}</span>
              ) : (
                <span className="flex items-center gap-1.5">
                  <Avatar name={g.principal} className="size-4 text-[9px]" />
                  {g.principal}
                </span>
              )}
              <RoleBadge role={g.role} />
            </a>
          ))}
        </div>
        {errors?.map((e) => (
          <div key={e} className="mt-2 flex items-center gap-1.5 text-sm text-destructive">
            <TriangleAlert className="size-4" /> {e}
          </div>
        ))}
      </div>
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
  visRole?: { role: RoleOrNone; vis: string };
  onSelect: (p: string) => void;
  onViewAs: (u: string) => void;
}) {
  const blob = (file: string) => (line?: number) => `${repo.url}/blob/${sha}/${file}${line ? `#L${line}` : ""}`;
  const chain = dirChain(path, type)
    .map((d) => model.perms[d])
    .filter((p): p is NonNullable<typeof p> => Boolean(p));
  const fileEntry = type === "file" ? model.perms[parentDir(path)]?.files[baseName(path)] : undefined;
  const filePerm = type === "file" ? model.perms[parentDir(path)] : undefined;
  const audience = users
    .map((u) => ({ user: u, ...resolve(model, u, path, type) }))
    .sort((a, b) => RANK[b.role] - RANK[a.role] || a.user.localeCompare(b.user));
  const me = viewAs ? resolve(model, viewAs, path, type) : null;
  const canRead = !viewAs || (visRole?.role ?? "none") !== "none";
  const parts = path ? path.split("/") : [];
  const withAccess = audience.filter((a) => a.role !== "none").length;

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
              {type === "dir" ? "Dossier" : "Fichier"} · {withAccess} personne{withAccess > 1 ? "s" : ""} sur {users.length} y {withAccess > 1 ? "ont" : "a"} accès
            </p>
          </div>
        </div>
      </div>

      {me && (
        <Card>
          <CardHeader>
            <CardTitle className="flex items-center gap-2">
              <Avatar name={viewAs} /> Accès de {viewAs}
              <span className="ml-auto">
                <RoleBadge role={me.role} />
              </span>
            </CardTitle>
            <CardDescription>
              {visRole?.vis === "traverse"
                ? `Dossier affiché en transit : ${viewAs} n'y a aucun droit, mais voit un fichier partagé à l'intérieur.`
                : "Chaque règle appliquée, de la racine vers ce chemin (équivalent de git-acl explain)."}
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <ol className="space-y-2.5">
              {me.steps.length === 0 && <li className="text-sm text-muted-foreground">Aucune règle ne donne accès à {viewAs}.</li>}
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
        <CardHeader>
          <CardTitle>Règles applicables</CardTitle>
          <CardDescription>Les fichiers .permissions lus de la racine vers {path ? baseName(path) : "la racine"}. Cliquer ouvre la ligne sur GitHub.</CardDescription>
        </CardHeader>
        <CardContent>
          {chain.length === 0 && !fileEntry && <p className="text-sm text-muted-foreground">Aucun .permissions sur ce chemin.</p>}
          {chain.map((p, i) => (
            <ScopeBlock
              key={p.path}
              title={p.path}
              scope={p.folder}
              link={blob(p.path)}
              errors={p.errors}
              last={i === chain.length - 1 && !fileEntry}
            />
          ))}
          {fileEntry && filePerm && (
            <ScopeBlock title={`${filePerm.path} → files["${baseName(path)}"]`} scope={fileEntry} link={blob(filePerm.path)} last />
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Qui a accès</CardTitle>
          <CardDescription>Cliquer sur une ligne pour voir le dépôt avec les yeux de cette personne.</CardDescription>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead className="w-40">Personne</TableHead>
                <TableHead className="w-32">Rôle</TableHead>
                <TableHead>Règle décisive</TableHead>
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
                          <Hint tip="push_mode: pr : les modifications passent par une PR.">
                            <GitPullRequest className="size-3.5 text-muted-foreground" />
                          </Hint>
                        )}
                      </span>
                    </TableCell>
                    <TableCell className="max-w-0 truncate text-muted-foreground">{decisive ? decisive.text : "Aucune règle"}</TableCell>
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
      .then((r) => (r.ok ? r.text() : `Erreur ${r.status}`))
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
