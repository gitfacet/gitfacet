import "server-only";
import { runCiMaintenance } from "@/lib/ci-maintenance";
import { expireTimedOutCiRuns } from "./ci-db";
import { reconcileRepositoryCiSecrets } from "./ci-reconcile";
import { pgPool } from "./db";

/** One tick at a time per replica: the next one is scheduled when the current one ends. */
export function startCiMaintenance() {
  async function tick() {
    try {
      const counts = await runCiMaintenance(pgPool, { expire: expireTimedOutCiRuns, sweep: reconcileRepositoryCiSecrets });
      console.log(JSON.stringify({ event: "ci_maintenance.completed", ...counts }));
    } catch {
      console.warn('{"event":"ci_maintenance.unavailable"}');
    }
    setTimeout(tick, 60 * 60 * 1000).unref();
  }
  setTimeout(tick, 30_000).unref();
}
