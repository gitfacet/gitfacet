// GET /api/health — public: 200 {"ok":true} if Postgres responds to SELECT 1, otherwise 503.
import { ping } from "@/lib/server/db";

export const dynamic = "force-dynamic";

export async function GET() {
  try {
    await ping();
    return Response.json({ ok: true }, { headers: { "Cache-Control": "no-store" } });
  } catch (err) {
    console.error("health: postgres unavailable", err instanceof Error ? err.message : "");
    return Response.json({ ok: false }, { status: 503, headers: { "Cache-Control": "no-store" } });
  }
}
