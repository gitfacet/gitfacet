// GET /llms.txt — plain-text instructions for AI assistants writing GitFacet permission files.
import { LLM_GUIDE } from "@/lib/docs/llm-guide";

export const dynamic = "force-static";

export function GET() {
  return new Response(LLM_GUIDE, {
    headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "public, max-age=3600" },
  });
}
