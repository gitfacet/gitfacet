// GET /docs.md — raw Markdown reference for agents that cannot parse the visual docs page.
import { docsMarkdown } from "@/lib/docs/integrations";

export const dynamic = "force-static";

export function GET() {
  return new Response(docsMarkdown(), {
    headers: { "Content-Type": "text/markdown; charset=utf-8", "Cache-Control": "public, max-age=3600" },
  });
}
