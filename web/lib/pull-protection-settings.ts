import { z } from "zod";
import { checkOrigin, isAdmin, type ApiResult, type OrgSession } from "./org.ts";
import { mergeProtectionPolicySchema, type MergeProtectionPolicy } from "./pulls.ts";

const repoId = z.uuid();
export const saveableMergeProtectionPolicySchema = mergeProtectionPolicySchema.refine(
  (value) => !value.enabled || value.protectedPaths.length > 0,
  "enabled merge protection requires at least one protected path",
);
const saveSchema = z
  .strictObject({ repoId, ...mergeProtectionPolicySchema.shape })
  .refine((value) => !value.enabled || value.protectedPaths.length > 0, "enabled merge protection requires at least one protected path");
const resetSchema = z.strictObject({ repoId });

export type PullProtectionSettingsDeps = {
  session: OrgSession | null;
  appUrl?: string;
  ownsRepo: (orgId: string, repoId: string) => Promise<boolean>;
  read: (orgId: string, repoId: string) => Promise<MergeProtectionPolicy | null>;
  list: (orgId: string) => Promise<{ repoId: string; policy: MergeProtectionPolicy }[]>;
  save: (orgId: string, repoId: string, policy: MergeProtectionPolicy, updatedBy: string) => Promise<void>;
  remove: (orgId: string, repoId: string) => Promise<void>;
};

const result = (status: number, error: string): ApiResult => ({ status, body: { error } });
const jsonContent = (req: Request) => req.headers.get("content-type")?.split(";")[0].trim().toLowerCase() === "application/json";

export async function pullProtectionSettings(req: Request, deps: PullProtectionSettingsDeps): Promise<ApiResult> {
  if (!deps.session?.orgId) return result(403, "forbidden");
  if (!isAdmin(deps.session)) return result(403, "not_admin");
  if ((req.method !== "GET" || req.headers.has("origin")) && !checkOrigin(req.headers.get("origin"), deps.appUrl)) {
    return result(403, "bad_origin");
  }
  const orgId = deps.session.orgId;
  if (req.method === "GET") {
    const raw = new URL(req.url).searchParams.get("repoId");
    if (raw === null) return { status: 200, body: { policies: await deps.list(orgId) } };
    const parsed = repoId.safeParse(raw);
    if (!parsed.success || !(await deps.ownsRepo(orgId, parsed.data))) return result(404, "not_found");
    return { status: 200, body: { policy: await deps.read(orgId, parsed.data) } };
  }
  if (req.method !== "PUT" && req.method !== "DELETE") return result(405, "method_not_allowed");
  if (!jsonContent(req)) return result(403, "forbidden");
  if (req.method === "DELETE") {
    const parsed = resetSchema.safeParse(await req.json().catch(() => null));
    if (!parsed.success) return result(400, "invalid_request");
    if (!(await deps.ownsRepo(orgId, parsed.data.repoId))) return result(404, "not_found");
    await deps.remove(orgId, parsed.data.repoId);
    return { status: 200, body: { policy: null } };
  }
  const parsed = saveSchema.safeParse(await req.json().catch(() => null));
  if (!parsed.success) return result(400, "invalid_request");
  if (!(await deps.ownsRepo(orgId, parsed.data.repoId))) return result(404, "not_found");
  const policy = {
    enabled: parsed.data.enabled,
    protectedPaths: parsed.data.protectedPaths,
    requireThirdPartyApproval: parsed.data.requireThirdPartyApproval,
    requireGreenCi: parsed.data.requireGreenCi,
  } satisfies MergeProtectionPolicy;
  await deps.save(orgId, parsed.data.repoId, policy, deps.session.userId);
  return { status: 200, body: { policy } };
}
