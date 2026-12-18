import { z } from "zod";
import { accountId, artifactName } from "./cloudflare-artifacts.ts";
import { configureTarget, listTargets, scheduleTarget } from "./facet-sync-store.ts";
import { identitiesAt, mayEditDirectory, type Caller, type IdentityReadDeps } from "./identities-save.ts";
import { checkOrigin } from "./org.ts";
import type { Queryable } from "./server/db.ts";

const configuration = z.strictObject({
  serviceAccountName: z.string().regex(/^agent-[a-z0-9][a-z0-9._-]*$/).max(64),
  accountId, namespace: artifactName, repoPrefix: artifactName.max(88),
  apiToken: z.string().regex(/^[!-~]+$/).max(4096),
});
type Access = { caller: Caller; deps: IdentityReadDeps; owns: (machine: string) => Promise<boolean> };
export type SyncApiDeps = {
  access: (repoId: string) => Promise<Access | null>;
  db: Queryable;
  enqueue: (id: string) => void;
  origin?: string;
};
type Operation = "list" | "configure" | "delete" | "sync";
const reply = (status: number, body: object) => Response.json(body, { status, headers: { "Cache-Control": "private, no-store" } });
const missing = () => reply(404, { error: "not_found" });

export async function handleSyncTarget(
  req: Request, op: Operation, { id, targetId }: { id: string; targetId?: string }, deps: SyncApiDeps,
) {
  if (op !== "list" && !checkOrigin(req.headers.get("origin"), deps.origin)) return reply(403, { error: "bad_origin" });
  try {
    const access = await deps.access(id);
    if (!access) return missing();
    const head = await access.deps.loadHead();
    // Only the session identity and root grant at this exact head authorize any target access.
    if (!mayEditDirectory(head.model, access.caller).ok) return missing();
    if (op === "list") return reply(200, { targets: await listTargets(deps.db, id) });
    if (op === "configure") {
      const parsed = configuration.safeParse(await req.json().catch(() => null));
      if (!parsed.success) return reply(422, { error: "invalid" });
      const { serviceAccountName, apiToken, accountId, namespace, repoPrefix } = parsed.data;
      const directory = await identitiesAt(access.deps, head.sha, head.model);
      const machine = directory.find((entry) => entry.type === "service" && entry.name === serviceAccountName)?.sub;
      if (!machine || !/^mch_[A-Za-z0-9]+$/.test(machine) || !(await access.owns(machine))) return missing();
      const saved = await configureTarget(deps.db, id, {
        service_account_name: serviceAccountName, machine_id: machine,
        account_id: accountId, namespace, repo_prefix: repoPrefix,
      }, apiToken);
      if (!saved) return reply(409, { error: "conflict" });
      deps.enqueue(saved);
      return reply(202, { id: saved });
    }
    if (!targetId || !z.uuid().safeParse(targetId).success ||
        !(await scheduleTarget(deps.db, id, targetId, op === "delete"))) return missing();
    deps.enqueue(targetId);
    return reply(202, { id: targetId });
  } catch {
    return reply(503, { error: "unavailable" });
  }
}
