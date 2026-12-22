import { createHash } from "node:crypto";
import type { CiRun } from "./ci-dispatch.ts";
export type CiConclusion = "success" | "failure" | "cancelled" | "timed_out";
export type CiCallbackDeps = {
  loadRunningByHash(hash: string): Promise<CiRun | null>;
  complete(run: CiRun, conclusion: CiConclusion, used: number, now: Date, logs?: string): Promise<boolean>;
  now?: () => Date;
  syncCheckRun?: (run: CiRun, conclusion: CiConclusion) => Promise<void>;
};
export class CiCallbackRefused extends Error { constructor() { super("callback_refused"); this.name = "CiCallbackRefused"; } }
const tokenHash = (s: string) => createHash("sha256").update(s).digest("hex");
export async function callbackCiJob(deps: CiCallbackDeps, authorization: string | null, conclusion: CiConclusion, logs?: string) {
  const match = /^Bearer ([A-Za-z0-9_-]+)$/.exec(authorization ?? "");
  if (!match) throw new CiCallbackRefused();
  const run = await deps.loadRunningByHash(tokenHash(match[1]));
  if (!run || run.status !== "running" || !run.started_at) throw new CiCallbackRefused();
  if (logs !== undefined && ((run.runner_provider !== "fly" && run.runner_provider !== "mock") ||
      typeof logs !== "string" || Buffer.byteLength(logs) > 1048576)) throw new CiCallbackRefused();
  const now = deps.now?.() ?? new Date(); const elapsed = Math.max(0, now.getTime() - run.started_at.getTime());
  const used = Math.min(run.timeout_minutes, Math.max(1, Math.ceil(elapsed / 60000)));
  if (!(await deps.complete(run, conclusion, used, now, logs))) throw new CiCallbackRefused();
  await deps.syncCheckRun?.(run, conclusion);
  return { ok: true };
}
export function timedOutCiRun(run: CiRun, now = new Date()): boolean {
  return (run.status === "queued" && run.claim_deadline.getTime() < now.getTime()) || (run.status === "running" && !!run.started_at && run.started_at.getTime() + (run.timeout_minutes + 5) * 60000 < now.getTime());
}
