// Service accounts: a machine id (`mch_…`, made by the web app) plus a `type: service` entry of `.org/identities.yaml` bound to
// it. The machine proves who the agent is (its M2M JWTs carry `sub` = machine id); the directory
// decides what it may do, like for a person. Creating one creates the machine, then commits the
// entry; if the commit fails the machine is deleted, so there are never machines the directory
// doesn't know. Tokens are short-lived JWTs (at most an hour, the gateway's limit), minted for the
// account's owner (if it has one) or a repository admin.
import type { RepoModel } from "./acl.ts";
import { applyChange, IdentityError, type DirectoryChange } from "./identities.ts";
import {
  directoryAt,
  fromGitHubError,
  fromIdentityError,
  identitiesAt,
  mayEditDirectory,
  mayMintToken,
  saveIdentityChange,
  type Caller,
  type Failure,
  type IdentityDeps,
  type IdentityReadDeps,
  type SaveOutcome,
} from "./identities-save.ts";

export interface MachineClient {
  /** Makes a new machine id (`mch_…`). */
  create(name: string): Promise<string>;
  remove(machineId: string): Promise<void>;
  /** A JWT M2M token for the machine, valid `seconds`. */
  mintJwt(machineId: string, seconds: number, secretId?: string, extraClaims?: Record<string, unknown>): Promise<{ token: string; expiresAt: number }>;
}

export interface MachineOwnership {
  register(machineId: string): Promise<void>;
  owns(machineId: string): Promise<boolean>;
  unregister(machineId: string): Promise<void>;
}

/** Token lifetimes offered, in seconds. The gateway refuses tokens living longer than an hour. */
export const TOKEN_TTLS = [900, 3600] as const;
export const DEFAULT_TTL = 3600;

export async function createServiceAccount(
  deps: IdentityDeps,
  machines: MachineClient,
  ownership: MachineOwnership,
  req: { name: string; owner?: string; caller: Caller; label: string; issuer?: string; digest?: string },
): Promise<SaveOutcome & { machineId?: string }> {
  // Check everything on the current head before creating anything.
  let head: { sha: string; model: RepoModel };
  try {
    head = await deps.loadHead();
    const who = mayEditDirectory(head.model, req.caller);
    if (!who.ok) return who;
    const dir = await directoryAt(deps, head.sha, head.model);
    applyChange(dir, change(req, "mch_check"));
  } catch (err) {
    if (err instanceof IdentityError) return fromIdentityError(err);
    return fromGitHubError(deps, err);
  }

  const machineId = await machines.create(req.label);
  try {
    await ownership.register(machineId);
  } catch (err) {
    await machines.remove(machineId).catch(() => {});
    throw err;
  }
  let outcome: SaveOutcome;
  try {
    outcome = await saveIdentityChange(deps, { change: change(req, machineId), caller: req.caller, digest: req.digest });
  } catch (err) {
    await ownership.unregister(machineId).catch(() => {});
    await machines.remove(machineId).catch(() => {});
    throw err;
  }
  if (!outcome.ok) {
    await ownership.unregister(machineId).catch(() => {});
    await machines.remove(machineId).catch(() => {});
    return outcome;
  }
  return { ...outcome, machineId };
}

/** The directory entry of a new service account bound to machine `sub`. */
export function change(req: { name: string; owner?: string; issuer?: string }, sub: string): DirectoryChange {
  return { action: "add_service", name: req.name, owner: req.owner, sub, iss: req.issuer };
}

/** Removes an identity; for a service account, removes its machine binding once the commit landed. */
export async function removeIdentity(
  deps: IdentityDeps,
  machines: MachineClient,
  ownership: MachineOwnership,
  req: { name: string; digest: string; caller: Caller },
): Promise<SaveOutcome> {
  let machineId: string | undefined;
  try {
    const head = await deps.loadHead();
    const target = (await identitiesAt(deps, head.sha, head.model)).find((i) => i.name === req.name);
    if (target?.type === "service") machineId = target.sub;
  } catch (err) {
    return fromGitHubError(deps, err);
  }
  const outcome = await saveIdentityChange(deps, { change: { action: "remove", name: req.name, digest: req.digest }, caller: req.caller });
  if (outcome.ok && machineId?.startsWith("mch_") && (await ownership.owns(machineId))) {
    // The directory no longer opens anything for it; the machine is only cleanup.
    await machines.remove(machineId).catch((err) => console.error("service account: machine not deleted:", (err as Error).message));
    await ownership.unregister(machineId).catch((err) => console.error("service account: ownership not deleted:", (err as Error).message));
  }
  return outcome;
}

export async function mintServiceToken(
  deps: IdentityReadDeps,
  machines: MachineClient,
  ownership: MachineOwnership,
  req: { name: string; seconds: unknown; caller: Caller },
): Promise<{ ok: true; token: string; expiresAt: number; name: string } | Failure> {
  const seconds = typeof req.seconds === "number" && (TOKEN_TTLS as readonly number[]).includes(req.seconds) ? req.seconds : null;
  if (seconds === null) return { ok: false, status: 422, error: "invalid", message: "Choose a token lifetime of 15 minutes or 1 hour." };
  let allowed;
  try {
    const head = await deps.loadHead();
    allowed = mayMintToken(head.model, await identitiesAt(deps, head.sha, head.model), req.caller, req.name);
  } catch (err) {
    return fromGitHubError(deps, err);
  }
  if (!allowed.ok) return allowed;
  if (!(await ownership.owns(allowed.machineId))) {
    return { ok: false, status: 404, error: "not_found", message: `No service account ${req.name} that you own.` };
  }
  const { token, expiresAt } = await machines.mintJwt(allowed.machineId, seconds);
  return { ok: true, token, expiresAt, name: req.name };
}

