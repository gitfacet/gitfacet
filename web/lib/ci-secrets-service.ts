import { safeFlySecret } from "./fly-ci-runners.ts";
import { z } from "zod";
import { validCiphertext } from "./ci-runner-pools.ts";
import { StaleCiPublicKeyError, validSecretName } from "./ci-secret-policy.ts";

export const opaqueSecretResponse = () => Response.json({ error: "not_found", message: "Not found" }, { status: 404, headers: { "Cache-Control": "no-store" } });
const folderSchema = z.string().min(1).max(1024).refine((value) => !value.split("/").some((part) => !part || part === "." || part === ".."));
const putSchema = z.union([
  z.strictObject({ folder: folderSchema, name: z.string(), key_id: z.string().min(1), encrypted_value: z.string().min(1) }),
  z.strictObject({ folder: folderSchema, name: z.string(), value: z.string().min(1).refine(v => !v.includes("\0")) }),
]);
const deleteSchema = z.strictObject({ folder: folderSchema, name: z.string() });

export type SecretContext = { mode?: "fly_vault" | "sealed_box"; folder: string; names: string[]; target: unknown; repoId: string; repo?: unknown;
  /** External pool: the value becomes an environment variable of the runner, as on Fly. */
  reservedNames?: boolean };
export type SecretServiceDeps = {
  authorize: (folder: string) => Promise<SecretContext | null>;
  folders?: () => Promise<string[] | null>;
  runner: {
    provision: (context: SecretContext) => Promise<void>;
    publicKey: (context: SecretContext) => Promise<{ key_id: string; public_key: string }>;
    list: (context: SecretContext) => Promise<string[]>;
    putFly?: (context: SecretContext, name: string, value: string) => Promise<void>;
    put: (context: SecretContext, name: string, encryptedValue: string, keyId: string) => Promise<void>;
    remove: (context: SecretContext, name: string) => Promise<void>;
  };
  commit: (context: SecretContext, names: string[]) => Promise<void>;
  record?: (context: SecretContext) => Promise<void>;
  reconcile?: (context: SecretContext) => Promise<void>;
  checkOrigin?: (request: Request) => boolean;
};

const noStore = (body: unknown, init?: ResponseInit) => Response.json(body, { ...init, headers: { "Cache-Control": "no-store", ...(init?.headers || {}) } });
const invalid = () => noStore({ error: "invalid_request", message: "Invalid secret request" }, { status: 400 });
const unavailable = () => noStore({ error: "unavailable", message: "CI secret service unavailable" }, { status: 503 });

export async function handleSecretsGet(request: Request, deps: SecretServiceDeps): Promise<Response> {
  const folder = new URL(request.url).searchParams.get("folder");
  if (folder === null) {
    const folders = await deps.folders?.();
    return folders ? noStore({ folders }) : opaqueSecretResponse();
  }
  const parsed = folderSchema.safeParse(folder);
  if (!parsed.success) return opaqueSecretResponse();
  const context = await deps.authorize(parsed.data);
  if (!context) return opaqueSecretResponse();
  try {
    const configured = new Set(await deps.runner.list(context));
    return noStore({ folder: context.folder, secrets: context.names.map((name) => ({ name, configured: configured.has(name) })) });
  } catch (error) {
    if (error instanceof Error && (error.name === "RunnerRepoNotFoundError" || (error as Error & { status?: number }).status === 404)) return noStore({ folder: context.folder, secrets: context.names.map((name) => ({ name, configured: false })) });
    return unavailable();
  }
}

export async function handleSecretsPublicKey(_request: Request, context: SecretContext | null, deps: SecretServiceDeps): Promise<Response> {
  if (!context) return opaqueSecretResponse();
  try { await deps.runner.provision(context); await deps.record?.(context); return noStore(context.mode === "fly_vault" ? { mode: "fly_vault" } : { mode: "sealed_box", ...await deps.runner.publicKey(context) }); }
  catch { return unavailable(); }
}

export async function handleSecretsPut(request: Request, deps: SecretServiceDeps): Promise<Response> {
  if (deps.checkOrigin && !deps.checkOrigin(request)) return noStore({ error: "bad_origin", message: "Request refused (unexpected origin)." }, { status: 403 });
  if ((request.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return invalid();
  const parsed = putSchema.safeParse(await request.json().catch(() => null));
  if (!parsed.success || !validSecretName(parsed.data?.name)) return invalid();
  const context = await deps.authorize(parsed.data.folder);
  if (!context) return opaqueSecretResponse();
  if ((context.mode === "fly_vault") !== ("value" in parsed.data)) return invalid();
  if (("value" in parsed.data || context.reservedNames) && !safeFlySecret(parsed.data.name)) return invalid();
  if (context.reservedNames && !("value" in parsed.data) && !validCiphertext(parsed.data.encrypted_value)) return invalid();
  if (!context.names.includes(parsed.data.name) && context.names.length >= 100) return noStore({ error: "quota", message: "A folder may declare at most 100 CI secrets." }, { status: 422 });
  try {
    await deps.runner.provision(context); await deps.record?.(context);
    if ("value" in parsed.data) {
      if (!deps.runner.putFly) return unavailable();
      await deps.runner.putFly(context, parsed.data.name, parsed.data.value);
    } else {
      const key = await deps.runner.publicKey(context);
      if (key.key_id !== parsed.data.key_id) return noStore({ error: "stale_key", message: "The CI public key changed. Fetch it again and retry." }, { status: 409 });
      await deps.runner.put(context, parsed.data.name, parsed.data.encrypted_value, parsed.data.key_id);
    }
    if (!context.names.includes(parsed.data.name)) {
      const names = [...context.names, parsed.data.name];
      try { await deps.commit(context, names); }
      catch { void deps.reconcile?.(context).catch(() => undefined); return noStore({ error: "retryable", message: "The secret was uploaded but its declaration could not be committed. Retry the operation." }, { status: 503 }); }
      await deps.runner.provision({ ...context, names });
    }
    return noStore({ ok: true });
  } catch (error) {
    if (error instanceof StaleCiPublicKeyError || (error instanceof Error && (error.name === "StaleCiPublicKeyError" || error.message.includes("stale CI public key")))) {
      return noStore({ error: "stale_key", message: "The CI public key changed. Fetch it again and retry." }, { status: 409 });
    }
    return unavailable();
  }
}

export async function handleSecretsDelete(request: Request, deps: SecretServiceDeps): Promise<Response> {
  if (deps.checkOrigin && !deps.checkOrigin(request)) return noStore({ error: "bad_origin", message: "Request refused (unexpected origin)." }, { status: 403 });
  if ((request.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase() !== "application/json") return invalid();
  const parsed = deleteSchema.safeParse(await request.json().catch(() => null));
  if (!parsed.success) return invalid();
  const context = await deps.authorize(parsed.data.folder);
  if (!context || !context.names.includes(parsed.data.name)) return opaqueSecretResponse();
  try {
    await deps.runner.remove(context, parsed.data.name);
    const names = context.names.filter((name) => name !== parsed.data.name);
    await deps.commit(context, names);
    try { await deps.runner.provision({ ...context, names }); }
    catch { return unavailable(); }
    return noStore({ ok: true });
  } catch { return noStore({ error: "retryable", message: "The declaration could not be committed. Retry the operation." }, { status: 503 }); }
}
