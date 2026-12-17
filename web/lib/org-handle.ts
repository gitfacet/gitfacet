import { AsyncLocalStorage } from "node:async_hooks";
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

export class EnrollmentRequiredError extends Error {
  constructor() {
    super("Enrollment required.");
    this.name = "EnrollmentRequiredError";
  }
}

type EnrollmentClaimContext = { claimedEnrollmentId?: string; slug?: string };

const enrollmentClaimStore = new AsyncLocalStorage<EnrollmentClaimContext>();

/** Records a claimed enrollment and attempted handle on the active request context for rollback. */
export function recordClaimedEnrollmentForRollback(enrollmentId: string, slug?: string): void {
  const current = enrollmentClaimStore.getStore();
  if (current) {
    current.claimedEnrollmentId = enrollmentId;
    if (slug !== undefined) current.slug = slug;
  }
}

/** Detects PostgreSQL unique_violation (`23505`) directly or wrapped in `.cause`. */
export function isUniqueConstraintError(error: unknown): boolean {
  const e = error as { code?: unknown; cause?: { code?: unknown } } | null;
  return e?.code === "23505" || e?.cause?.code === "23505";
}

export type EnrollmentRollbackDeps = {
  releaseEnrollment(enrollmentId: string): Promise<unknown>;
  isHandleTaken(slug: string): Promise<boolean>;
};

/**
 * Runs a handler inside an async context tracking any newly claimed enrollment and invokes
 * `releaseEnrollment` ONLY on definitive insert rejections (4xx, `23505` unique violation, or
 * a confirmed concurrent handle collision). Ambiguous 5xx/timeout errors keep `renewEnrollment`'s
 * settling window intact.
 */
export async function runWithEnrollmentRollback<T>(
  fn: () => Promise<T>,
  deps: EnrollmentRollbackDeps,
): Promise<T> {
  const context: EnrollmentClaimContext = {};
  return enrollmentClaimStore.run(context, async () => {
    const confirmedTaken = async () =>
      context.slug !== undefined && (await deps.isHandleTaken(context.slug).catch(() => false));

    try {
      const result = await fn();
      if (result instanceof Response && !result.ok && context.claimedEnrollmentId) {
        const definitive =
          (result.status >= 400 && result.status < 500) || (await confirmedTaken());
        if (definitive) {
          await deps.releaseEnrollment(context.claimedEnrollmentId).catch(() => undefined);
        }
      }
      return result;
    } catch (error) {
      if (context.claimedEnrollmentId) {
        const definitive = isUniqueConstraintError(error) || (await confirmedTaken());
        if (definitive) {
          await deps.releaseEnrollment(context.claimedEnrollmentId).catch(() => undefined);
        }
      }
      throw error;
    }
  });
}

export type PrepareOrganizationCreationInput = {
  slug: string;
  userId: string;
  email: string;
  emailVerified: boolean;
  metadata: Record<string, unknown>;
  enrollmentMetadataKey: string;
};

export type PrepareOrganizationCreationDeps = {
  lookup: OrgHandleLookup;
  isPlatformAdminUser(userId: string, emailVerified: boolean): Promise<boolean>;
  claimEnrollment(email: string): Promise<string | null>;
  onEnrollmentClaimed?(enrollmentId: string, slug: string): void;
};

/**
 * Strips any client-supplied enrollment metadata, validates handle syntax and uniqueness before
 * claiming an enrollment, and attaches the claimed enrollment id when applicable.
 */
export async function prepareOrganizationCreation(
  input: PrepareOrganizationCreationInput,
  deps: PrepareOrganizationCreationDeps,
): Promise<{ slug: string; metadata: Record<string, unknown>; enrollmentId: string | null }> {
  const { [input.enrollmentMetadataKey]: _forged, ...metadata } = input.metadata;
  const slug = await validateOrgHandleBeforeEnrollment(input.slug, deps.lookup);
  if (await deps.isPlatformAdminUser(input.userId, input.emailVerified)) {
    return { slug, metadata, enrollmentId: null };
  }
  const enrollmentId = input.emailVerified ? await deps.claimEnrollment(input.email) : null;
  if (!enrollmentId) throw new EnrollmentRequiredError();
  deps.onEnrollmentClaimed?.(enrollmentId, slug);
  return {
    slug,
    metadata: { ...metadata, [input.enrollmentMetadataKey]: enrollmentId },
    enrollmentId,
  };
}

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
