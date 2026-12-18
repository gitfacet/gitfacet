import "server-only";
import { after } from "next/server";
import type { SyncApiDeps } from "@/lib/facet-sync-api";
import { pgPool } from "./db";
import { runFacetSync } from "./facet-sync";
import { readableRepo, serviceAccountOwnership } from "./repo-write";
import { currentIdentity, currentSession } from "./session";

export const syncApi: SyncApiDeps = {
  db: pgPool,
  origin: process.env.APP_URL,
  async access(id) {
    const session = await currentSession();
    if (!session?.orgId) return null;
    const caller = await currentIdentity();
    if (!caller) return null;
    const target = await readableRepo(session.orgId, id);
    if (target instanceof Response || target.repo.defaultBranch !== "main") return null;
    return { caller, deps: target.deps, owns: serviceAccountOwnership(target.repo).owns };
  },
  enqueue(id) {
    // The durable due time is already committed. A crashed request is picked up by the poller.
    after(async () => {
      try {
        await runFacetSync(id);
      } catch {
        console.warn('{"event":"facet_sync.worker_unavailable"}');
      }
    });
  },
};
