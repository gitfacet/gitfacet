// GET /llms-full.txt — one plain-text fetch containing the concise guide and full integration reference.
import { docsMarkdown } from "@/lib/docs/integrations";
import { LLM_GUIDE } from "@/lib/docs/llm-guide";

export const dynamic = "force-static";

export function GET() {
  const content = [
    "# GitFacet full agent reference",
    "",
    "This file combines /llms.txt, /docs.md, and the copyable integration prompts from /integrations.",
    "",
    "--- /llms.txt ---",
    "",
    LLM_GUIDE,
    "",
    "--- /docs.md and /integrations ---",
    "",
    docsMarkdown(),
  ].join("\\n");
  return new Response(content, {
    headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "public, max-age=3600" },
  });
}
