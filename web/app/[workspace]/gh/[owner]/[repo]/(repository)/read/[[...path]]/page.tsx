import Link from "next/link";
import { notFound, redirect } from "next/navigation";
import { BookOpen, ChevronRight, ExternalLink, FileText, Lock, Pencil } from "lucide-react";
import { FileEditor } from "@/components/reader/file-editor";
import { Markdown } from "@/components/reader/markdown";
import { PdfViewer } from "@/components/reader/pdf-viewer";
import { PermissionsMenu } from "@/components/reader/permissions-menu";
import { ViewAsRole } from "@/components/reader/view-as";
import { NodeIcon } from "@/components/reader/reader-sidebar";
import {
  canReadFile,
  directoryFile,
  findNode,
  isMarkdown,
  isSafePath,
  looksBinary,
  outline,
  pageNode,
  pageTitle,
  parseMarkdown,
  readmeOf,
  type Block,
  type ReaderNode,
} from "@/lib/reader";
import { canEditFile, editableText } from "@/lib/file-edit";
import { folderAccess } from "@/lib/folder-access";
import { IdentitiesSection } from "@/components/reader/identities-section";
import { DIRECTORY_ALIAS, isDirectoryPath } from "@/lib/identities";
import { GroupsSection } from "@/components/reader/groups-section";
import { GROUP_RE, GROUPS_DIR } from "@/lib/groups";
import { AddYourself } from "@/components/onboarding/add-yourself";
import { flashFrom } from "@/components/dashboard/dashboard-view";
import { githubWebUrl } from "@/lib/server/env";
import { pdfDisplay, pdfUrl } from "@/lib/reader-pdf";
import { readerContext, readerView, readFile, readOwnFile } from "@/lib/server/reader";
import { currentSession } from "@/lib/server/session";
import { readerPath } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

type Params = { workspace: string; owner: string; repo: string; path?: string[] };

const decode = (s: string) => {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
};

/** A markdown page minus its leading level-1 heading, which becomes the page title. */
function splitTitle(blocks: Block[]): { title: string | null; body: Block[] } {
  const first = blocks[0];
  if (first?.t === "heading" && first.level === 1) {
    const text = first.c.map((i) => ("v" in i ? i.v : "")).join("");
    return { title: text || null, body: blocks.slice(1) };
  }
  return { title: null, body: blocks };
}

type Doc =
  | { kind: "markdown"; file: string; blocks: Block[]; truncated: boolean }
  | { kind: "text"; text: string; truncated: boolean }
  | { kind: "pdf"; name: string; href: string }
  | { kind: "too-large" }
  | { kind: "binary" }
  | { kind: "error"; message?: string };

export default async function ReaderPage({ params, searchParams }: { params: Promise<Params>; searchParams: Promise<{ setup?: string; github_error?: string; group?: string; branch?: string; edit?: string }> }) {
  const sp = await searchParams;
  const { workspace: slug, owner, repo, path: segments = [] } = await params;
  const caller = await readerContext(slug, owner, repo, sp.branch);
  if (caller.kind !== "ok") notFound(); // the layout already rendered the reason
  // Everything below uses `ctx`: when an admin views as someone else, it only holds what both can read.
  const { ctx, viewAs } = await readerView(caller, () => readerContext(slug, owner, repo));
  const viewing = viewAs?.current ?? null;

  // Params may arrive encoded or not depending on the router: take the reading that names a visible path.
  const rawPath = segments.join("/");
  const decodedPath = segments.map(decode).join("/");
  const path = findNode(ctx.tree, decodedPath) ? decodedPath : rawPath;
  if (!isSafePath(path)) notFound();
  const me = ctx.me ?? "";
  const canAddSelf = !ctx.me && (await currentSession())?.orgRole === "org:admin";
  const node = pageNode(ctx.tree, ctx.model, me, path, ctx.facetRoles);
  const repoName = ctx.record.githubRepo.split("/")[1];
  const branchQuery = ctx.branch !== ctx.record.defaultBranch ? `?branch=${encodeURIComponent(ctx.branch)}` : "";
  const link = (p: string, hash = "") => readerPath(ctx.workspace.slug, ctx.record.githubRepo, p) + branchQuery + hash;
  // Only a file the reader sees is named here: anyone else gets the usual "No page here".
  const directory = directoryFile(ctx.tree);
  if (path === DIRECTORY_ALIAS && directory) redirect(link(directory));

  // Unknown, or hidden by the reader's rights: same answer, so the page reveals nothing.
  if (!node) {
    return (
      <Page crumbs={crumbs(path, repoName, link)}>
        <div className="flex flex-col items-start gap-3 pt-10">
          <Lock className="size-10 text-muted-foreground" />
          <h1 className="text-3xl font-bold tracking-tight">No page here</h1>
          <p className="text-muted-foreground">
            {viewing
              ? `This page doesn't exist, or ${viewing} can't read it.`
              : "This page doesn't exist, or your rights in this repository don't let you read it."}
          </p>
          <Link href={link("")} className="text-sm underline underline-offset-4">
            Back to {repoName}
          </Link>
        </div>
      </Page>
    );
  }

  const access = folderAccess(ctx.model, me, path, node.type, ctx.facetRoles, ctx.hiddenParentDirs);
  // Repository admins of this head change groups; the server checks it again on every change.
  const groupAdmin = !!ctx.me && (ctx.isRepoAdmin ?? ctx.model.org.admins.includes(ctx.me));
  const groupsPage = node.type === "dir" && path === GROUPS_DIR;
  const groupFile = node.type === "file" ? GROUP_RE.exec(path)?.[1] : undefined;

  // A folder shows its README (when readable) and its sub-pages; a file shows its contents.
  const docNode: ReaderNode | null = node.type === "file" ? node : readmeOf(node);
  // Only to offer the editor: the server and the gateway check the caller's rights again on save.
  const mayEdit = !!docNode && !viewing && !!ctx.me && ctx.branch === ctx.record.defaultBranch && canEditFile(ctx.facetRoles?.[docNode.path], docNode.path);
  if (sp.edit !== undefined && mayEdit && node.type === "file") {
    const file = await readOwnFile(ctx, path).catch(() => null);
    const editable = file && editableText(file.bytes);
    return (
      <Page crumbs={crumbs(path, repoName, link)} wide readOnly={false}>
        {editable?.ok ? (
          <FileEditor key={path} url={`/api/org/repos/${ctx.record.id}/file`} path={path} text={editable.text} branch={ctx.branch} doneHref={link(path)} />
        ) : (
          <Notice>
            {editable ? editable.reason : "This file couldn't be opened right now. Reload to try again."}{" "}
            <Link href={link(path)} className="underline underline-offset-4">
              Back to the file
            </Link>
          </Notice>
        )}
      </Page>
    );
  }
  let doc: Doc | null = null;
  const pdf = docNode && pdfDisplay(docNode.path, ctx.model.entries.find((e) => e.path === docNode.path)?.size);
  if (docNode && pdf && canReadFile(ctx.model, me, docNode.path, ctx.facetRoles)) {
    // The viewer asks for the file itself, and the server checks the rights again then.
    doc = pdf === "pdf" ? { kind: "pdf", name: docNode.name, href: pdfUrl(ctx.record.id, docNode.path, branchQuery ? ctx.branch : null) } : { kind: "too-large" };
  } else if (docNode && canReadFile(ctx.model, me, docNode.path, ctx.facetRoles)) {
    try {
      const { text, truncated } = await readFile(ctx.source, ctx.sha, docNode.path);
      if (looksBinary(text)) doc = { kind: "binary" };
      else if (isMarkdown(docNode.path)) doc = { kind: "markdown", file: docNode.path, blocks: parseMarkdown(text), truncated };
      else doc = { kind: "text", text, truncated };
    } catch (err) {
      console.error("reader: file:", (err as Error).message);
      doc = {
        kind: "error",
        message: (err as { status?: number }).status === 409
          ? "The repository changed while this page was loading. Reload to read the new version."
          : undefined,
      };
    }
  }

  let title = path === "" ? repoName : pageTitle(path);
  let body: Block[] = [];
  if (doc?.kind === "markdown") {
    const split = splitTitle(doc.blocks);
    if (split.title) title = split.title;
    body = split.body;
  }
  const headings = doc?.kind === "markdown" ? outline(body).filter((h) => h.level <= 3) : [];
  const githubHref = `${githubWebUrl()}/${ctx.record.githubRepo}/${node.type === "dir" ? "tree" : "blob"}/${ctx.branch}/${path}`;

  if (groupsPage) {
    return (
      <Page crumbs={crumbs(path, repoName, link)} wide readOnly={!groupAdmin}>
        <GroupsSection repoId={ctx.record.id} model={ctx.model} me={ctx.me ?? ""} admin={groupAdmin} link={link} initial={sp.group ?? null} />
      </Page>
    );
  }

  // The directory of identities on the served branch gets its own page; other branches show the file.
  if (node.type === "file" && isDirectoryPath(path) && doc?.kind === "text" && ctx.branch === ctx.record.defaultBranch) {
    return (
      <Page crumbs={crumbs(path, repoName, link)} wide readOnly={!groupAdmin}>
        <IdentitiesSection caller={caller} viewing={viewing}>
          <CodeView text={doc.text} />
        </IdentitiesSection>
      </Page>
    );
  }

  const editLink =
    mayEdit && docNode && doc && "truncated" in doc && !doc.truncated ? (
      <Link href={`${link(docNode.path)}?edit=1`} prefetch={false} className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 hover:bg-muted hover:text-foreground">
        <Pencil className="size-3.5" />
        {node.type === "dir" ? `Edit ${docNode.name}` : "Edit"}
      </Link>
    ) : null;

  return (
    <Page
      readOnly={!editLink}
      crumbs={crumbs(path, repoName, link)}
      actions={
        <>
          {editLink}
          {doc?.kind === "pdf" && (
            <a href={doc.href} target="_blank" rel="noreferrer noopener" className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 hover:bg-muted hover:text-foreground">
              <FileText className="size-3.5" />
              <span className="max-sm:sr-only">Open PDF</span>
            </a>
          )}
          {viewing ? <ViewAsRole name={viewing} role={access.role} /> : ctx.branch === ctx.record.defaultBranch && <PermissionsMenu
            key={access.dir}
            access={access}
            repoName={repoName}
            url={`/api/org/repos/${ctx.record.id}/permissions`}
          />}
          <a href={githubHref} target="_blank" rel="noreferrer noopener" className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 hover:bg-muted hover:text-foreground">
            <ExternalLink className="size-3.5" />
            GitHub
          </a>
        </>
      }
      aside={
        headings.length >= 3 ? (
          <nav aria-label="On this page" className="space-y-1 text-[13px]">
            <p className="mb-2 font-medium text-muted-foreground">On this page</p>
            {headings.map((h) => (
              <a key={h.id} href={`#${h.id}`} className="block truncate text-muted-foreground hover:text-foreground" style={{ paddingLeft: (h.level - 1) * 10 }}>
                {h.text}
              </a>
            ))}
          </nav>
        ) : null
      }
    >
      <header className="mb-6">
        <div className="mb-4 flex size-[72px] items-center justify-center rounded-xl bg-muted/70">
          {path === "" ? <BookOpen className="size-9 text-foreground/70" /> : <NodeIcon node={node} className="size-9 text-foreground/70" />}
        </div>
        <h1 className="text-[2.5rem] leading-[1.15] font-bold tracking-tight break-words">{title}</h1>
        <p className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground">
          <span className="font-mono text-xs">{path || ctx.record.githubRepo}</span>
          <span>·</span>
          <span>
            {ctx.branch} @ <span className="font-mono text-xs">{ctx.sha.slice(0, 7)}</span>
          </span>
        </p>
      </header>

      {!ctx.me && (
        <Notice>
          {canAddSelf ? (
            <AddYourself repoId={ctx.record.id} repoName={ctx.record.githubRepo} from={link("")} resume={sp.setup === ctx.record.id} error={flashFrom({ github_error: sp.github_error })?.text ?? null}>
              <p>You have no rights to read these pages yet. If you can write to this repository on GitHub, you can add yourself.</p>
            </AddYourself>
          ) : (
            <p>
              You aren&apos;t in this repository&apos;s directory (<code className="font-mono">.org/identities.yaml</code>) yet, so you have no
              rights to read its pages. Ask a repository admin to add you.
            </p>
          )}
        </Notice>
      )}

      {groupFile && groupFile !== "all" && (
        <Notice>
          <Link href={`${link(GROUPS_DIR)}${branchQuery ? "&" : "?"}group=${encodeURIComponent(groupFile)}`} className="font-medium text-foreground underline underline-offset-4">
            {groupAdmin ? `Edit @${groupFile} in Groups` : `See @${groupFile} in Groups`}
          </Link>
        </Notice>
      )}

      {doc?.kind === "markdown" && <Markdown blocks={body} file={doc.file} link={link} />}
      {doc?.kind === "text" && <CodeView text={doc.text} />}
      {doc?.kind === "pdf" && <PdfViewer key={doc.href} href={doc.href} name={doc.name} />}
      {doc?.kind === "too-large" && <Notice>This PDF is over 2 MB, so it can&apos;t be shown here. Clone the repository to open it.</Notice>}
      {doc?.kind === "binary" && <Notice>This file isn&apos;t text, so it can&apos;t be shown here. Open it on GitHub or clone the repository.</Notice>}
      {doc?.kind === "error" && <Notice>{doc.message ?? "This page couldn't be read from GitHub. Try again in a moment."}</Notice>}
      {doc && "truncated" in doc && doc.truncated && <Notice>This file is long: only its first 512 KiB are shown.</Notice>}
      {node.type === "dir" && docNode && node.children!.length > 0 && <hr className="my-8" />}

      {node.type === "dir" && <SubPages node={node} skip={docNode?.path} link={link} reader={viewing ?? "you"} />}
    </Page>
  );
}

function crumbs(path: string, repoName: string, link: (p: string) => string) {
  const parts = path ? path.split("/") : [];
  return [{ label: repoName, href: link("") }, ...parts.map((p, i) => ({ label: p, href: link(parts.slice(0, i + 1).join("/")) }))];
}

function Page({ crumbs, actions, aside, wide = false, readOnly = true, children }: {
  crumbs: { label: string; href: string }[];
  actions?: React.ReactNode;
  aside?: React.ReactNode;
  /** A page that needs more than a column of text, such as the group editor. */
  wide?: boolean;
  readOnly?: boolean;
  children: React.ReactNode;
}) {
  return (
    // The page is its own scroll container (inside the reader shell), so each page opens at the top.
    <div data-reader-scroll className="h-full overflow-y-auto overscroll-contain">
      <div className="sticky top-0 z-10 flex h-11 items-center justify-between gap-4 border-b border-transparent bg-background/90 px-4 backdrop-blur">
        <nav aria-label="Breadcrumb" className="flex min-w-0 items-center gap-0.5 text-sm text-muted-foreground">
          {crumbs.map((c, i) => (
            <span key={c.href} className="flex min-w-0 items-center gap-0.5">
              {i > 0 && <ChevronRight className="size-3.5 shrink-0 opacity-50" />}
              <Link
                href={c.href}
                className={`truncate rounded px-1.5 py-0.5 hover:bg-muted hover:text-foreground ${i === crumbs.length - 1 ? "text-foreground" : ""}`}
              >
                {c.label}
              </Link>
            </span>
          ))}
        </nav>
        <div className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground">
          {readOnly && (
            <span className="mr-1 inline-flex items-center gap-1 rounded-full border px-2 py-0.5">
              <Lock className="size-3" />
              Read only
            </span>
          )}
          {actions}
        </div>
      </div>
      <div className="flex justify-center gap-10 px-6 sm:px-12">
        <article className={`w-full ${wide ? "max-w-[1080px]" : "max-w-[720px]"} pt-14 pb-32`}>{children}</article>
        {aside && (
          <div className="hidden w-48 shrink-0 xl:block">
            <div className="sticky top-16 mt-14 max-h-[calc(100dvh-49px-6rem)] overflow-y-auto">{aside}</div>
          </div>
        )}
      </div>
    </div>
  );
}

function Notice({ children }: { children: React.ReactNode }) {
  return <div className="my-4 rounded-md bg-muted/70 px-4 py-3 text-sm text-muted-foreground">{children}</div>;
}

function CodeView({ text }: { text: string }) {
  const lines = text.replace(/\n$/, "").split("\n");
  return (
    <div className="overflow-x-auto rounded-md bg-muted/70 py-3 font-mono text-[13px] leading-6">
      <table className="border-collapse">
        <tbody>
          {lines.map((l, i) => (
            <tr key={i}>
              <td className="select-none pr-4 pl-4 text-right align-top text-muted-foreground/60">{i + 1}</td>
              <td className="pr-4 whitespace-pre">{l}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function SubPages({ node, skip, link, reader }: { node: ReaderNode; skip?: string; link: (p: string) => string; reader: string }) {
  const pages = node.children!.filter((c) => c.path !== skip);
  if (pages.length === 0) return node.children!.length === 0 ? <Notice>Nothing {reader} can read in this folder.</Notice> : null;
  return (
    <section>
      <p className="mb-1 text-sm font-medium text-muted-foreground">Pages</p>
      <ul className="-mx-2">
        {pages.map((c) => (
          <li key={c.path}>
            <Link href={link(c.path)} className="flex items-center gap-2.5 rounded-md px-2 py-1.5 hover:bg-muted">
              <NodeIcon node={c} className="size-[18px] shrink-0 text-muted-foreground" />
              <span className="truncate border-b border-foreground/20 leading-snug font-medium">{c.type === "dir" ? c.name : pageTitle(c.path)}</span>
              {c.type === "dir" && <span className="text-xs text-muted-foreground">{c.children!.length} items</span>}
            </Link>
          </li>
        ))}
      </ul>
    </section>
  );
}
