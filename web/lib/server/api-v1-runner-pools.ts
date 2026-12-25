import "server-only";
import { apiError, apiJson, type ApiCaller } from "@/lib/api-v1-auth";
import { runnerPoolSettings, type PoolRoute } from "@/lib/ci-runner-pool-settings";
import { invalidBody, readApiBody } from "./api-v1-auth";
import { appUrl } from "./auth";
import { poolSettingsDepsFor } from "./ci-runner-pool-deps";
import { userWorkspace } from "./user-workspaces";

const MESSAGES: Record<string, string> = {
  invalid_request:
    "Use lowercase letters, digits, dots, dashes or underscores for the name and labels. A pool has 1 to 32 distinct labels, none starting with \"managed:\". An encryption key is 32 bytes in base64.",
  name_taken: "A pool with this name already exists.",
  ci_job_oidc_not_configured: "External runners are not enabled on this server: it has no signing key for job identities.",
};

/**
 * The runner pools of one of the caller's workspaces, with the rules, storage and audit log of the
 * browser routes (/api/org/workspace/runner-pools). 404 for anyone outside the workspace.
 */
export async function workspaceRunnerPools(req: Request, caller: ApiCaller, slug: string, route: PoolRoute = {}): Promise<Response> {
  const workspace = await userWorkspace(caller.id, { slug });
  if (!workspace) return apiError(404, "not_found");
  // The Origin check protects cookie sessions. A bearer token needs none, so ours is passed.
  const origin = new URL(appUrl()).origin;
  const init: RequestInit = { method: req.method, headers: { origin, "Content-Type": "application/json" } };
  if (req.method === "POST" || req.method === "PATCH") {
    const body = await readApiBody(req);
    if (!body) return invalidBody();
    init.body = JSON.stringify(body);
  }
  const session = { userId: caller.id, orgId: workspace.id, orgRole: workspace.role };
  // The audit log reads the caller's address from the real request.
  const deps = { ...poolSettingsDepsFor(req, session), appUrl: origin };
  const { status, body } = await runnerPoolSettings(new Request(req.url, init), deps, route);
  const { error } = body as { error?: string };
  return error ? apiError(status, error, MESSAGES[error]) : apiJson(body, status);
}
