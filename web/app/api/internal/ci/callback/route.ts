import { completeCiRun } from "@/lib/server/ci-lifecycle";
import { readLimited } from "@/lib/internal-api";
import { z } from "zod";
import { callbackCiJob, CiCallbackRefused } from "@/lib/ci-callback-service";
import { dbRun } from "@/lib/server/ci-db";
import { query, withTransaction } from "@/lib/server/db";
import { announceCiRun } from "@/lib/server/webhook-events";
import { after } from "next/server";
export async function POST(req: Request) {
  // JSON can encode one byte as six characters (e.g. escaped controls).
  const raw = await readLimited(req, 6 * 1048576 + 1024);
  let body: unknown;
  try { body = raw && JSON.parse(new TextDecoder().decode(raw)); } catch { body = null; }
  const parsed = z.strictObject({ logs: z.string().optional(), conclusion: z.enum(["success", "failure", "cancelled", "timed_out"]) }).safeParse(body); const headers = { "Cache-Control": "no-store" };
  if (!parsed.success) return Response.json({ error: "callback_refused" }, { status: 403, headers });
  try {
    return Response.json(await callbackCiJob({
      loadRunningByHash: async (hash) => { const r = await query("SELECT * FROM ci_runs WHERE callback_token_hash=$1 AND status='running'", [hash]); return r.rows[0] ? dbRun(r.rows[0] as Record<string, unknown>) : null; },
      complete: async (run, conclusion, ...rest) => {
        const completed = await withTransaction(tx => completeCiRun(tx, run, conclusion, ...rest));
        if (completed) after(() => announceCiRun(run, conclusion));
        return completed;
      },
    }, req.headers.get("authorization"), parsed.data.conclusion, parsed.data.logs), { headers });
  } catch (e) { if (e instanceof CiCallbackRefused) return Response.json({ error: "callback_refused" }, { status: 403, headers }); throw e; }
}
