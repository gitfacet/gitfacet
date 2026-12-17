// GET /.well-known/agent-skills/index.json — Agent Skills Discovery v0.2.0 manifest with SHA-256 digest.
import { agentSkillDiscoveryIndex } from "@/lib/docs/agent-skill";

export const dynamic = "force-static";

export function GET() {
  return new Response(JSON.stringify(agentSkillDiscoveryIndex(), null, 2) + "\n", {
    headers: { "Content-Type": "application/json; charset=utf-8", "Cache-Control": "public, max-age=3600" },
  });
}
