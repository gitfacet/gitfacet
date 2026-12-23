"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import { BookOpen, Check, ChevronRight, ChevronsUpDown, DatabaseBackup, Eye, FileCode, FileText, Folder, GitPullRequest, IdCard, KeyRound, Pencil, PlugZap, ShieldCheck, Terminal, type LucideIcon } from "lucide-react";
import { ROLE_PLAIN } from "@/components/access";
import { ViewAsSelect } from "@/components/reader/view-as";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover";
import type { Role } from "@/lib/acl";
import type { ReaderNode } from "@/lib/reader";
import { cn } from "@/lib/utils";
import type { ViewAs } from "@/lib/view-as";

const isDoc = (name: string) => /\.(md|markdown|mdx|txt|pdf)$/i.test(name);

/** Repository path shown by the current URL, below `base` (".../read"). */
function currentPath(pathname: string, base: string): string {
  if (!pathname.startsWith(base)) return "";
  return pathname
    .slice(base.length)
    .split("/")
    .filter(Boolean)
    .map((s) => {
      try {
        return decodeURIComponent(s);
      } catch {
        return s;
      }
    })
    .join("/");
}

const ancestors = (path: string) => path.split("/").map((_, i, a) => a.slice(0, i + 1).join("/"));

export function NodeIcon({ node, open, className }: { node: ReaderNode; open?: boolean; className?: string }) {
  if (node.type === "dir") return <Folder className={cn(className, open && "fill-current/10")} />;
  return isDoc(node.name) ? <FileText className={className} /> : <FileCode className={className} />;
}

const ROLE_ICON: Record<Role, LucideIcon> = { admin: ShieldCheck, write: Pencil, read: Eye };

/** What the person can do in a folder: full access, edit or view. */
function FolderRole({ role, folder }: { role: Role; folder: string }) {
  const Icon = ROLE_ICON[role];
  const { label, desc } = ROLE_PLAIN[role];
  return (
    <span role="img" aria-label={`${folder}: ${label}`} title={`${label}: ${desc.toLowerCase()}`} className="flex size-5 shrink-0 items-center justify-center text-muted-foreground/70">
      <Icon className="size-3.5" />
    </span>
  );
}

function Row({ node, roles, depth, base, query, current, open, toggle }: {
  node: ReaderNode;
  roles: Record<string, Role>;
  depth: number;
  base: string;
  query: string;
  current: string;
  open: Set<string>;
  toggle: (path: string) => void;
}) {
  const isOpen = open.has(node.path);
  const active = current === node.path;
  const href = `${base}/${node.path.split("/").map(encodeURIComponent).join("/")}${query}`;
  return (
    <li>
      <div
        className={cn(
          "group flex h-[30px] items-center gap-1 rounded-md pr-2 text-sm text-foreground/75 transition-colors hover:bg-foreground/[0.055]",
          active && "bg-foreground/[0.07] font-medium text-foreground",
        )}
        style={{ paddingLeft: 4 + depth * 14 }}
      >
        {node.type === "dir" ? (
          <button
            type="button"
            onClick={() => toggle(node.path)}
            aria-label={isOpen ? `Collapse ${node.name}` : `Expand ${node.name}`}
            aria-expanded={isOpen}
            className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-foreground/10"
          >
            <ChevronRight className={cn("size-3.5 transition-transform", isOpen && "rotate-90")} />
          </button>
        ) : (
          <span className="size-5 shrink-0" />
        )}
        <Link
          href={href}
          onClick={() => node.type === "dir" && !isOpen && toggle(node.path)}
          className="flex min-w-0 flex-1 items-center gap-2 py-1"
          aria-current={active ? "page" : undefined}
        >
          <NodeIcon node={node} open={isOpen} className="size-4 shrink-0 text-muted-foreground" />
          <span className="truncate">{node.name}</span>
        </Link>
        {roles[node.path] && <FolderRole role={roles[node.path]} folder={node.name} />}
      </div>
      {node.type === "dir" && isOpen && (
        <ul>
          {node.children!.length === 0 ? (
            <li className="py-1 text-xs text-muted-foreground" style={{ paddingLeft: 30 + (depth + 1) * 14 }}>
              No pages inside
            </li>
          ) : (
            node.children!.map((c) => <Row key={c.path} node={c} roles={roles} depth={depth + 1} base={base} query={query} current={current} open={open} toggle={toggle} />)
          )}
        </ul>
      )}
    </li>
  );
}

/** Switches between the repositories the person can read (shown only when there are several). */
function RepoSwitcher({ workspace, workspaceHref, repos, current }: {
  workspace: string;
  workspaceHref: string | null;
  repos: { name: string; href: string }[];
  current: string;
}) {
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger className="flex w-full items-center justify-between gap-1 rounded px-2 py-0.5 text-xs text-muted-foreground hover:bg-foreground/[0.055] hover:text-foreground data-popup-open:bg-foreground/[0.055]">
        <span className="truncate">{workspace}</span>
        <ChevronsUpDown className="size-3.5 shrink-0" />
      </PopoverTrigger>
      <PopoverContent align="start" className="w-60">
        <PopoverTitle className="px-2 py-1.5 text-xs text-muted-foreground">Repositories</PopoverTitle>
        <ul>
          {repos.map((r) => (
            <li key={r.name}>
              <Link
                href={r.href}
                onClick={() => setOpen(false)}
                aria-current={r.name === current ? "page" : undefined}
                className="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-muted"
              >
                <BookOpen className="size-4 shrink-0 text-muted-foreground" />
                <span className="min-w-0 flex-1 truncate">{r.name}</span>
                {r.name === current && <Check className="size-4 shrink-0" />}
              </Link>
            </li>
          ))}
        </ul>
        {workspaceHref && (
          <Link href={workspaceHref} onClick={() => setOpen(false)} className="mt-1 block border-t px-2 pt-2 pb-1.5 text-xs text-muted-foreground hover:text-foreground">
            Workspace dashboard
          </Link>
        )}
      </PopoverContent>
    </Popover>
  );
}

const SETTINGS_CLOSED = "gitfacet:reader-settings-closed";
const settingsRow = "flex items-center gap-2 rounded-md px-2 py-1.5 text-xs text-muted-foreground";

/** How to set up and use the repository, above the tree. Folded or not is remembered on this device. */
function RepositorySettings({ links }: { links: { href: string; label: string; icon: LucideIcon }[] }) {
  const pathname = usePathname();
  const [open, setOpen] = useState(true);
  useEffect(() => {
    try {
      if (localStorage.getItem(SETTINGS_CLOSED)) setOpen(false);
    } catch {
      // Storage is blocked: the block starts open.
    }
  }, []);
  const change = (next: boolean) => {
    setOpen(next);
    try {
      if (next) localStorage.removeItem(SETTINGS_CLOSED);
      else localStorage.setItem(SETTINGS_CLOSED, "1");
    } catch {
      // Not remembered.
    }
  };
  return (
    <Collapsible open={open} onOpenChange={change} className="shrink-0 border-b px-2 py-2">
      <CollapsibleTrigger className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium text-foreground/80 hover:bg-foreground/[0.055] hover:text-foreground">
        <ChevronRight className={cn("size-4 shrink-0 text-muted-foreground transition-transform", open && "rotate-90")} />
        Repository settings
      </CollapsibleTrigger>
      <CollapsibleContent className="pt-1">
        {links.map(({ href, label, icon: Icon }) => (
          <Link
            key={href}
            href={href}
            aria-current={pathname === href ? "page" : undefined}
            className={cn(settingsRow, "hover:bg-foreground/[0.055] hover:text-foreground", pathname === href && "bg-foreground/[0.07] font-medium text-foreground")}
          >
            <Icon className="size-3.5 shrink-0" />
            {label}
          </Link>
        ))}
      </CollapsibleContent>
    </Collapsible>
  );
}

export function ReaderSidebar({ tree, roles, base, title, workspace, workspaceHref, peopleHref, secretsHref, backupHref, pullsHref, connectHref, assistantHref, repos, current: currentRepo, viewAs, branch, defaultBranch }: {
  tree: ReaderNode;
  /** What the person the tree is for can do in each folder. */
  roles: Record<string, Role>;
  base: string;
  title: string;
  workspace: string;
  /** Workspace dashboard, for admins; `null` for members, who only have the reader. */
  workspaceHref: string | null;
  /** Repositories to switch between; empty when there's only one. */
  repos: { name: string; href: string }[];
  current: string;
  /** The page of `.org/identities.yaml`, when the reader sees that file. */
  peopleHref?: string;
  /** The repository's CI secrets page; only managed repositories have one. */
  secretsHref?: string;
  /** The GitHub backup of a managed repository, for workspace admins. */
  backupHref?: string;
  /** The repository's pull requests. */
  pullsHref: string;
  /** The repository's own page: how to clone it, and its branches. */
  connectHref: string;
  /** How to use these pages from an AI assistant. */
  assistantHref: string;
  /** Whose rights the tree shows, for workspace admins; `null` when they can't change it. */
  viewAs: ViewAs | null;
  branch?: string;
  defaultBranch?: string;
}) {
  const pathname = usePathname();
  const searchParams = useSearchParams();
  const reading = pathname === base || pathname.startsWith(`${base}/`);
  const onPulls = pathname === pullsHref || pathname.startsWith(`${pullsHref}/`);
  const current = currentPath(pathname, base);
  const activeBranch = branch || searchParams.get("branch") || defaultBranch;
  const query = activeBranch && defaultBranch && activeBranch !== defaultBranch ? `?branch=${encodeURIComponent(activeBranch)}` : "";
  const [open, setOpen] = useState<Set<string>>(() => new Set(current ? ancestors(current) : []));

  // Opening a page from a link in the content unfolds the way to it.
  useEffect(() => {
    if (!current) return;
    setOpen((prev) => {
      const missing = ancestors(current).filter((p) => !prev.has(p));
      return missing.length ? new Set([...prev, ...missing]) : prev;
    });
  }, [current]);

  const toggle = (path: string) =>
    setOpen((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  const settings = [
    ...(peopleHref ? [{ href: peopleHref, label: "People & service accounts", icon: IdCard }] : []),
    ...(secretsHref ? [{ href: secretsHref, label: "Secrets", icon: KeyRound }] : []),
    ...(backupHref ? [{ href: backupHref, label: "GitHub backup", icon: DatabaseBackup }] : []),
    { href: connectHref, label: "Connect with Git", icon: Terminal },
    { href: assistantHref, label: "Connect your AI assistant", icon: PlugZap },
  ];

  return (
    <aside className="hidden h-full w-64 shrink-0 flex-col border-r bg-muted/40 md:flex">
      <RepositorySettings links={settings} />
      <div className="shrink-0 border-b px-2 py-2">
        <Link href={pullsHref} aria-current={onPulls ? "page" : undefined} className={cn("flex items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium text-foreground/80 hover:bg-foreground/[0.055] hover:text-foreground", onPulls && "bg-foreground/[0.07] text-foreground")}>
          <GitPullRequest className="size-4 shrink-0 text-muted-foreground" />
          Pull requests
        </Link>
      </div>
      {viewAs && (
        <div className="flex shrink-0 items-center gap-2 px-4 pt-3 text-xs text-muted-foreground">
          <Eye className="size-3.5 shrink-0" />
          <span className="shrink-0">View as</span>
          <ViewAsSelect viewAs={viewAs} />
        </div>
      )}
      <div className="px-3 pt-3 pb-2">
        {repos.length > 1 ? (
          <RepoSwitcher workspace={workspace} workspaceHref={workspaceHref} repos={repos} current={currentRepo} />
        ) : workspaceHref ? (
          <Link href={workspaceHref} className="block truncate px-2 text-xs text-muted-foreground hover:text-foreground">
            {workspace}
          </Link>
        ) : (
          <p className="truncate px-2 text-xs text-muted-foreground">{workspace}</p>
        )}
        <Link
          href={`${base}${query}`}
          className={cn(
            "mt-1 flex items-center gap-2 rounded-md px-2 py-1.5 text-sm font-semibold hover:bg-foreground/[0.055]",
            reading && current === "" && "bg-foreground/[0.07]",
          )}
        >
          <BookOpen className="size-4 shrink-0" />
          <span className="truncate">{title}</span>
        </Link>
      </div>
      <nav aria-label="Pages" className="min-h-0 flex-1 overflow-y-auto px-2 pb-4">
        {tree.children!.length === 0 ? (
          <p className="px-3 py-2 text-xs text-muted-foreground">Nothing {viewAs?.current ?? "you"} can read here.</p>
        ) : (
          <ul>
            {tree.children!.map((c) => (
              <Row key={c.path} node={c} roles={roles} depth={0} base={base} query={query} current={current} open={open} toggle={toggle} />
            ))}
          </ul>
        )}
      </nav>
    </aside>
  );
}
