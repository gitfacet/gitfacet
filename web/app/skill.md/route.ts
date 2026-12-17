// GET /skill.md — direct markdown copy of the GitFacet Agent Skill (SKILL.md).
import { AGENT_SKILL } from "@/lib/docs/agent-skill";

export const dynamic = "force-static";

export function GET() {
  return new Response(AGENT_SKILL, {
    headers: { "Content-Type": "text/markdown; charset=utf-8", "Cache-Control": "public, max-age=3600" },
  });
}
