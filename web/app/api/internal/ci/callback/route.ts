import { z } from "zod";
import { callbackCiJob, CiCallbackRefused } from "@/lib/ci-callback-service";
export async function POST(req: Request) {
  const parsed = z.strictObject({ conclusion: z.enum(["success", "failure", "cancelled"]) }).safeParse(await req.json().catch(() => null)); const headers = { "Cache-Control": "no-store" };
  if (!parsed.success) return Response.json({ error: "callback_refused" }, { status: 403, headers });
  try { return Response.json(await callbackCiJob({ loadRunningByHash: async () => null, complete: async () => false }, req.headers.get("authorization"), parsed.data.conclusion), { headers }); } catch (e) { if (e instanceof CiCallbackRefused) return Response.json({ error: "callback_refused" }, { status: 403, headers }); throw e; }
}
