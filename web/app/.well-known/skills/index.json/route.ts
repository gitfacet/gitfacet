// GET /.well-known/skills/index.json — well-known discovery index for `npx skills add`.
import { agentSkillWellKnownIndex } from "@/lib/docs/agent-skill";

export const dynamic = "force-static";

export function GET() {
  return new Response(JSON.stringify(agentSkillWellKnownIndex(), null, 2) + "\n", {
    headers: { "Content-Type": "application/json; charset=utf-8", "Cache-Control": "public, max-age=3600" },
  });
}
