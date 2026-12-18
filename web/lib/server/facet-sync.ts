import "server-only";
import { claimTarget, syncLease } from "@/lib/facet-sync-store";
import { callSyncGateway, syncFacet } from "@/lib/facet-sync";
import { pgPool } from "./db";

export async function runFacetSync(id?: string) {
  const job = await claimTarget(pgPool, id);
  if (!job) return false;
  await syncFacet(job, { lease: syncLease(pgPool, job), gateway: (op) => callSyncGateway(job, op) });
  return true;
}

export function startFacetSync() {
  async function tick() {
    let delay = 30_000;
    try {
      if (await runFacetSync()) delay = 1_000;
    } catch {
      console.warn('{"event":"facet_sync.worker_unavailable"}');
    }
    setTimeout(tick, delay).unref();
  }
  setTimeout(tick, 5_000).unref();
}
