import "server-only";
import type { PoolSettingsDeps } from "../ci-runner-pool-settings";
import { jobOidcKey } from "../ci-job-oidc";
import { auditRequest } from "./audit-request";
import { createPool, disablePool, getPool, listPools, listRunners, mintRegistrationToken, revokeRunner, updatePool } from "./ci-runner-pools";
import { query, withTransaction } from "./db";
import { currentSession } from "./session";
import { store } from "./store";

export async function poolSettingsDeps(req: Request): Promise<PoolSettingsDeps> {
  const db = { query };
  const session = await currentSession();
  return {
    session,
    audit: (event) => auditRequest(req, session, event),
    appUrl: process.env.APP_URL,
    requireOidcKey: () => { jobOidcKey(); },
    async store(orgId) {
      const workspace = await store.getWorkspaceByOrg(orgId);
      if (!workspace) return null;
      const id = workspace.id;
      return {
        list: () => listPools(db, id),
        get: (poolId) => getPool(db, id, poolId),
        runners: (poolId) => listRunners(db, id, poolId),
        create: (input, userId) => withTransaction(async (tx) => {
          const pool = await createPool(tx, id, input, userId);
          if (!pool) return null;
          return { pool, token: (await mintRegistrationToken(tx, id, pool.id, false, userId))! };
        }),
        update: (poolId, patch) => withTransaction((tx) => updatePool(tx, id, poolId, patch)),
        disable: (poolId) => withTransaction((tx) => disablePool(tx, id, poolId)),
        mintToken: (poolId, ephemeralOnly, userId) => mintRegistrationToken(db, id, poolId, ephemeralOnly, userId),
        revoke: (poolId, runnerId) => revokeRunner(db, id, poolId, runnerId),
      };
    },
  };
}
