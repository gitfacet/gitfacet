// The PDFs of the reader. The viewer runs in the browser and asks for the file on its own: this
// answer resolves the caller's rights again, before the file is read.
import { isPdf, isSafePath, pageNode } from "./reader.ts";
import type { OkContext } from "./view-as.ts";

/** The gateway sends no larger file (`MAX_BLOB_BYTES` in server/crates/facet-engine/src/read.rs). */
export const MAX_PDF_BYTES = 2 * 1024 * 1024;

/**
 * How the reader shows the file at `path`: in the PDF viewer, not at all because it is too large, or
 * (`null`) by reading it like any other. A tiny ".pdf" is read first: it is most likely a Git LFS
 * pointer, which is text.
 */
export function pdfDisplay(path: string, size: number | undefined): "pdf" | "too-large" | null {
  if (!isPdf(path) || size === undefined || size < 1024) return null;
  return size > MAX_PDF_BYTES ? "too-large" : "pdf";
}

/** Address of the PDF at `path` on `branch` (`null` for the default one). */
export function pdfUrl(repoId: string, path: string, branch: string | null): string {
  const query = new URLSearchParams({ path, ...(branch ? { branch } : {}) });
  return `/api/org/repos/${encodeURIComponent(repoId)}/pdf?${query}`;
}

const plain = (status: number, text: string) =>
  new Response(text, { status, headers: { "Content-Type": "text/plain; charset=utf-8", "X-Content-Type-Options": "nosniff" } });

export const pdfNotFound = () => plain(404, "This page doesn't exist, or your rights in this repository don't let you read it.");
export const pdfUnavailable = () => plain(503, "This file couldn't be read right now. Try again in a moment.");

/** `inline`, with an ASCII fallback name and the real one in UTF-8 (RFC 6266). */
function disposition(name: string): string {
  const ascii = name.replace(/[^\x20-\x7e]|["\\%]/g, "_");
  const utf8 = encodeURIComponent(name.toWellFormed()).replace(/['()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
  return `inline; filename="${ascii}"; filename*=UTF-8''${utf8}`;
}

/**
 * The PDF at `path` for the person `ctx` stands for. Hidden, missing and not a PDF all get the same
 * 404. `read` is only called once their rights on that exact path are checked.
 */
export async function pdfResponse<Source>(
  ctx: OkContext<Source>,
  path: string,
  read: (source: Source, sha: string, path: string) => Promise<Uint8Array<ArrayBuffer>>,
): Promise<Response> {
  if (!ctx.me || !isSafePath(path) || !isPdf(path)) return pdfNotFound();
  const node = pageNode(ctx.tree, ctx.model, ctx.me, path, ctx.facetRoles);
  if (node?.type !== "file") return pdfNotFound();
  if ((ctx.model.entries.find((e) => e.path === path)?.size ?? 0) > MAX_PDF_BYTES) return plain(413, "This PDF is too large to be shown here (more than 2 MB).");
  try {
    return new Response(await read(ctx.source, ctx.sha, path), {
      headers: {
        // Always this type, never sniffed: a file that only claims to be a PDF can't run as a page.
        "Content-Type": "application/pdf",
        "X-Content-Type-Options": "nosniff",
        "Content-Disposition": disposition(node.name),
      },
    });
  } catch (err) {
    return (err as { status?: number }).status === 404 ? pdfNotFound() : pdfUnavailable();
  }
}
