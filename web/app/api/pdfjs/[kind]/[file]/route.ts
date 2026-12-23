import { readFile } from "node:fs/promises";
import { join } from "node:path";

export const dynamic = "force-dynamic";

// Data files PDF.js asks for while drawing some PDFs: character maps (Chinese, Japanese, Korean),
// the standard fonts, and the plain JS image decoders. They come from the pdfjs-dist package, never
// from a repository. next.config.ts copies them into the standalone build.
const FILES: Record<string, { name: RegExp; type: string }> = {
  cmaps: { name: /^[\w-]+\.bcmap$/, type: "application/octet-stream" },
  standard_fonts: { name: /^[\w-]+\.(pfb|ttf)$/, type: "application/octet-stream" },
  wasm: { name: /^[\w-]+_nowasm_fallback\.js$/, type: "text/javascript; charset=utf-8" },
};

export async function GET(_request: Request, { params }: { params: Promise<{ kind: string; file: string }> }) {
  const { kind, file } = await params;
  const known = Object.hasOwn(FILES, kind) ? FILES[kind] : null;
  if (!known?.name.test(file)) return new Response(null, { status: 404 });
  try {
    const bytes = await readFile(join(process.cwd(), "node_modules", "pdfjs-dist", kind, file));
    return new Response(new Uint8Array(bytes), { headers: { "Content-Type": known.type } });
  } catch {
    return new Response(null, { status: 404 });
  }
}
