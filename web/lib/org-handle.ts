import type { Store } from "./store.ts";
import { slugProblem, type SlugProblem } from "./workspace-paths.ts";

export function normalizeOrgHandle(raw: string): string {
  return raw.trim().toLowerCase();
}

export type OrgHandleLookup = {
  getWorkspaceBySlug(slug: string): Promise<unknown | null>;
  hasOrganizationSlug(slug: string): Promise<boolean>;
};

export type OrgHandleCheck = {
  slug: string;
  problem: SlugProblem | null;
  taken: boolean;
};

/** Checks a normalized handle against both the app workspace and Better Auth registries. */
export async function checkOrgHandle(raw: string, deps: OrgHandleLookup): Promise<OrgHandleCheck> {
  const slug = normalizeOrgHandle(raw);
  const problem = slugProblem(slug);
  if (problem) return { slug, problem, taken: false };
  const [workspace, organization] = await Promise.all([
    deps.getWorkspaceBySlug(slug),
    deps.hasOrganizationSlug(slug),
  ]);
  return { slug, problem: null, taken: !!workspace || organization };
}

export class OrgHandleValidationError extends Error {
  readonly kind: "invalid" | "taken";
  readonly problem?: SlugProblem;
  constructor(kind: "invalid" | "taken", problem?: SlugProblem) {
    super(kind === "taken" ? "That organization handle is already taken." : "That organization handle is invalid.");
    this.name = "OrgHandleValidationError";
    this.kind = kind;
    this.problem = problem;
  }
}

/** Validates a handle before an invite-only enrollment is claimed. */
export async function validateOrgHandleBeforeEnrollment(raw: string, deps: OrgHandleLookup): Promise<string> {
  const result = await checkOrgHandle(raw, deps);
  if (result.problem) throw new OrgHandleValidationError("invalid", result.problem);
  if (result.taken) throw new OrgHandleValidationError("taken");
  return result.slug;
}

export const validateOrgHandle = validateOrgHandleBeforeEnrollment;

export type HandleAvailableDeps = {
  currentSession(): Promise<unknown | null>;
  canCreateWorkspace(): Promise<boolean>;
  store: Pick<Store, "getWorkspaceBySlug">;
  hasOrganizationSlug(slug: string): Promise<boolean>;
};

function response(body: unknown, status = 200): Response {
  return Response.json(body, {
    status,
    headers: { "Cache-Control": "no-store, private" },
  });
}

/** Handles the authenticated organization-handle availability endpoint. */
export async function handleOrgHandleAvailableRequest(req: Request, deps: HandleAvailableDeps): Promise<Response> {
  const session = await deps.currentSession();
  if (!session || !(await deps.canCreateWorkspace())) return response({ error: "forbidden" }, 403);

  const raw = new URL(req.url).searchParams.get("slug");
  if (raw === null) return response({ error: "invalid_request" }, 400);

  const result = await checkOrgHandle(raw, {
    getWorkspaceBySlug: deps.store.getWorkspaceBySlug.bind(deps.store),
    hasOrganizationSlug: deps.hasOrganizationSlug,
  });
  if (result.problem) return response({ available: false, reason: result.problem });
  if (result.taken) return response({ available: false, reason: "taken" });
  return response({ available: true });
}

export const handleOrgHandleAvailable = handleOrgHandleAvailableRequest;
