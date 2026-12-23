import Link from "next/link";
import { notFound, redirect } from "next/navigation";
import { BookOpen, ChevronRight, FileText, Lock, Pencil } from "lucide-react";
import { FileEditor } from "@/components/reader/file-editor";
import { Markdown } from "@/components/reader/markdown";
import { PdfViewer } from "@/components/reader/pdf-viewer";
import { PermissionsMenu } from "@/components/reader/permissions-menu";
import { ViewAsRole } from "@/components/reader/view-as";
import { NodeIcon } from "@/components/reader/reader-sidebar";
import { canEditFile, editableText } from "@/lib/file-edit";
import { folderAccess } from "@/lib/folder-access";
import { IdentitiesSection } from "@/components/reader/identities-section";
import { DIRECTORY_ALIAS, isDirectoryPath } from "@/lib/identities";
import { GroupsSection } from "@/components/reader/groups-section";
import { GROUP_RE, GROUPS_DIR } from "@/lib/groups";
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
import { pdfDisplay, pdfUrl } from "@/lib/reader-pdf";
import { managedReaderContext, readerView, readFile, readOwnFile } from "@/lib/server/reader";
import { managedReaderPath, RESERVED_WORKSPACE_SECTIONS } from "@/lib/workspace-paths";

export const dynamic = "force-dynamic";

type Doc =
  | { kind: "markdown"; file: string; blocks: Block[]; truncated: boolean }
  | { kind: "text"; text: string; truncated: boolean }
  | { kind: "pdf"; name: string; href: string }
  | { kind: "too-large" }
  | { kind: "binary" }
  | { kind: "error"; message?: string };

const decode = (value: string): string => {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
};

function splitTitle(blocks: Block[]) {
  const first = blocks[0];
  if (first?.t === "heading" && first.level === 1) {
    return {
      title: first.c.map((item) => ("v" in item ? item.v : "")).join("") || null,
      body: blocks.slice(1),
    };
  }
  return { title: null, body: blocks };
}

function crumbs(path: string, name: string, link: (path: string) => string) {
  const parts = path ? path.split("/") : [];
  return [
    { label: name, href: link("") },
    ...parts.map((part, index) => ({
      label: part,
      href: link(parts.slice(0, index + 1).join("/")),
    })),
  ];
}

export default async function ManagedReaderPage({
  params,
  searchParams,
}: {
  params: Promise<{ workspace: string; repo: string; path?: string[] }>;
  searchParams: Promise<{ group?: string; branch?: string; edit?: string }>;
}) {
  const { workspace: slug, repo: repoSlug, path: segments = [] } = await params;
  const sp = await searchParams;
  if (RESERVED_WORKSPACE_SECTIONS.has(repoSlug.toLowerCase())) notFound();

  const caller = await managedReaderContext(slug, repoSlug, sp.branch);
  if (caller.kind !== "ok") notFound();
  // Everything below uses `ctx`: when an admin views as someone else, it only holds what both can read.
  const { ctx, viewAs } = await readerView(caller, () => managedReaderContext(slug, repoSlug));
  const viewing = viewAs?.current ?? null;

  const raw = segments.join("/");
  const decoded = segments.map(decode).join("/");
  const path = findNode(ctx.tree, decoded) ? decoded : raw;
  if (!isSafePath(path)) notFound();

  const me = ctx.me ?? "";
  const name = ctx.record.repoSlug ?? repoSlug;
  const branchQuery = ctx.branch !== ctx.record.defaultBranch ? `?branch=${encodeURIComponent(ctx.branch)}` : "";
  const link = (target: string, hash = "") => `${managedReaderPath(ctx.workspace.slug, name, target)}${branchQuery}${hash}`;
  // Only a file the reader sees is named here: anyone else gets the usual "No page here".
  const directory = directoryFile(ctx.tree);
  if (path === DIRECTORY_ALIAS && directory) redirect(link(directory));
  const node = pageNode(ctx.tree, ctx.model, me, path, ctx.facetRoles);
  if (!node) {
    return (
      <Page crumbs={crumbs(path, name, link)}>
        <div className="flex flex-col items-start gap-3 pt-10">
          <Lock className="size-10 text-muted-foreground" />
          <h1 className="text-3xl font-bold">No page here</h1>
          <p className="text-muted-foreground">{viewing ? `This page doesn't exist, or ${viewing} can't read it.` : "This page doesn't exist, or your rights don't let you read it."}</p>
          <Link href={link("")} className="text-sm underline">
            Back to {name}
          </Link>
        </div>
      </Page>
    );
  }

  const access = folderAccess(ctx.model, me, path, node.type, ctx.facetRoles, ctx.hiddenParentDirs);
  // Repository admins of this head change groups; the server checks it again on every change.
  const groupAdmin = !!ctx.me && (ctx.isRepoAdmin ?? ctx.model.org.admins.includes(ctx.me));
  const groupFile = node.type === "file" ? GROUP_RE.exec(path)?.[1] : undefined;
  if (node.type === "dir" && path === GROUPS_DIR) {
    return (
      <Page crumbs={crumbs(path, name, link)} wide readOnly={!groupAdmin}>
        <GroupsSection repoId={ctx.record.id} model={ctx.model} me={ctx.me ?? ""} admin={groupAdmin} link={link} initial={sp.group ?? null} />
      </Page>
    );
  }
  const docNode: ReaderNode | null = node.type === "file" ? node : readmeOf(node);
  // Only to offer the editor: the server and the gateway check the caller's rights again on save.
  const mayEdit = !!docNode && !viewing && !!ctx.me && ctx.branch === ctx.record.defaultBranch && canEditFile(ctx.facetRoles?.[docNode.path], docNode.path);
  if (sp.edit !== undefined && mayEdit && node.type === "file") {
    const file = await readOwnFile(ctx, path).catch(() => null);
    const editable = file && editableText(file.bytes);
    return (
      <Page crumbs={crumbs(path, name, link)} wide readOnly={false}>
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
      const result = await readFile(ctx.source, ctx.sha, docNode.path);
      if (looksBinary(result.text)) {
        doc = { kind: "binary" };
      } else if (isMarkdown(docNode.path)) {
        doc = { kind: "markdown", file: docNode.path, blocks: parseMarkdown(result.text), truncated: result.truncated };
      } else {
        doc = { kind: "text", text: result.text, truncated: result.truncated };
      }
    } catch (err) {
      doc = {
        kind: "error",
        message: (err as { status?: number }).status === 409
          ? "The repository changed while this page was loading. Reload to read the new version."
          : undefined,
      };
    }
  }

  // The directory of identities on the served branch gets its own page; other branches show the file.
  if (node.type === "file" && isDirectoryPath(path) && doc?.kind === "text" && ctx.branch === ctx.record.defaultBranch) {
    return (
      <Page crumbs={crumbs(path, name, link)} wide readOnly={!groupAdmin}>
        <IdentitiesSection caller={caller} viewing={viewing}>
          <CodeView text={doc.text} />
        </IdentitiesSection>
      </Page>
    );
  }

  let title = path === "" ? name : pageTitle(path);
  let body: Block[] = [];
  if (doc?.kind === "markdown") {
    const split = splitTitle(doc.blocks);
    if (split.title) title = split.title;
    body = split.body;
  }
  const headings = doc?.kind === "markdown" ? outline(body).filter((heading) => heading.level <= 3) : [];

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
      crumbs={crumbs(path, name, link)}
      actions={
        <>
          {editLink}
          {doc?.kind === "pdf" && (
            <a href={doc.href} target="_blank" rel="noreferrer noopener" className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 hover:bg-muted hover:text-foreground">
              <FileText className="size-3.5" />
              <span className="max-sm:sr-only">Open PDF</span>
            </a>
          )}
          {viewing ? <ViewAsRole name={viewing} role={access.role} /> : ctx.branch === ctx.record.defaultBranch ? <PermissionsMenu
          key={access.dir}
          access={access}
          repoName={name}
          url={`/api/org/repos/${ctx.record.id}/permissions`}
        /> : null}
        </>
      }
      aside={
        headings.length >= 3 ? (
          <nav aria-label="On this page" className="space-y-1 text-[13px]">
            <p className="mb-2 font-medium text-muted-foreground">On this page</p>
            {headings.map((heading) => (
              <a
                key={heading.id}
                href={`#${heading.id}`}
                className="block truncate text-muted-foreground hover:text-foreground"
                style={{ paddingLeft: (heading.level - 1) * 10 }}
              >
                {heading.text}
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
        <h1 className="break-words text-[2.5rem] leading-[1.15] font-bold tracking-tight">{title}</h1>
        <p className="mt-3 flex flex-wrap items-center gap-x-3 text-sm text-muted-foreground">
          <span className="font-mono text-xs">{path || name}</span>
          <span>·</span>
          <span>
            {ctx.branch} @ <span className="font-mono text-xs">{ctx.sha.slice(0, 7)}</span>
          </span>
        </p>
      </header>
      {!ctx.me && (
        <div className="my-4 rounded-md bg-muted/70 px-4 py-3 text-sm text-muted-foreground">
          You aren't in this repository's directory yet. Ask a repository admin to add you.
        </div>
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
      {doc?.kind === "binary" && <Notice>This file isn't text, so it can't be shown here.</Notice>}
      {doc?.kind === "error" && <Notice>{doc.message ?? "This page couldn't be read right now. Try again in a moment."}</Notice>}
      {doc && "truncated" in doc && doc.truncated && <Notice>This file is long. Only its first 512 KiB are shown.</Notice>}
      {node.type === "dir" && <SubPages node={node} skip={docNode?.path} link={link} />}
    </Page>
  );
}

function Page({
  crumbs: items,
  actions,
  aside,
  wide = false,
  readOnly = true,
  children,
}: {
  crumbs: { label: string; href: string }[];
  actions?: React.ReactNode;
  aside?: React.ReactNode;
  /** A page that needs more than a column of text, such as the group editor. */
  wide?: boolean;
  readOnly?: boolean;
  children: React.ReactNode;
}) {
  return (
    <div data-reader-scroll className="h-full overflow-y-auto overscroll-contain">
      <div className="sticky top-0 z-10 flex h-11 items-center justify-between gap-4 border-b border-transparent bg-background/90 px-4 backdrop-blur">
        <nav aria-label="Breadcrumb" className="flex min-w-0 items-center gap-0.5 text-sm text-muted-foreground">
          {items.map((item, index) => (
            <span key={item.href} className="flex min-w-0 items-center gap-0.5">
              {index > 0 && <ChevronRight className="size-3.5 shrink-0 opacity-50" />}
              <Link
                href={item.href}
                className={`truncate rounded px-1.5 py-0.5 hover:bg-muted hover:text-foreground ${index === items.length - 1 ? "text-foreground" : ""}`}
              >
                {item.label}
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
            <div className="sticky top-16 mt-14">{aside}</div>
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
  return <pre className="overflow-x-auto rounded-md bg-muted/70 p-4 font-mono text-[13px] leading-6">{text}</pre>;
}

function SubPages({ node, skip, link }: { node: ReaderNode; skip?: string; link: (path: string) => string }) {
  return (
    <div className="mt-8 space-y-1">
      {node.children
        ?.filter((child) => child.path !== skip)
        .map((child) => (
          <Link key={child.path} href={link(child.path)} className="flex items-center gap-2 rounded-md border px-3 py-2 text-sm hover:bg-muted">
            <NodeIcon node={child} className="size-4 text-muted-foreground" />
            {child.name}
          </Link>
        ))}
    </div>
  );
}
