import "server-only";
import { tryGetCurrentAuthEndpointContext } from "@better-auth/core/context";
import type { InternalAdapter } from "@better-auth/core";
import { escapeSlack } from "@/lib/request-access";
import { getPendingAccount } from "./enrollment";
import { FORM_SUBMISSIONS_CHANNEL, postSlackMessage, slackEnabled } from "./slack";

// What happens when an account's email becomes verified. Anyone may sign up with any address, so
// what was attached to an account before its email was proved belongs to nobody in particular.

/** The code sent at sign-up: the one step that keeps a password chosen before the email was proved. */
const SIGN_UP_CODE_PATH = "/email-otp/verify-email";
/** The answer of Google or GitHub. */
const PROVIDER_CALLBACK_PATH = "/callback/:id";

type ProviderKey = { providerId: string; accountId: string };

/** Removes the sign-in methods and sessions an account got before its email was proved. */
async function dropUnprovedAccess(adapter: InternalAdapter, userId: string, path: string | undefined, usedNow: ProviderKey | undefined): Promise<void> {
  let kept: (account: ProviderKey) => boolean;
  if (path === SIGN_UP_CODE_PATH) kept = (a) => a.providerId === "credential";
  else if (path === PROVIDER_CALLBACK_PATH && usedNow) kept = (a) => a.providerId === usedNow.providerId && a.accountId === usedNow.accountId;
  else {
    await adapter.deleteAccounts(userId);
    await adapter.deleteUserSessions(userId);
    return;
  }
  const dropped = (await adapter.findAccounts(userId)).filter((account) => !kept(account));
  for (const account of dropped) await adapter.deleteAccount(account.id);
  if (dropped.length || path !== SIGN_UP_CODE_PATH) await adapter.deleteUserSessions(userId);
}

/**
 * Watches every update that turns an unverified email into a verified one, whatever the endpoint
 * (email code, Google, GitHub, direct call). The sign-in methods and sessions that came before it go
 * first: if that fails, the email stays unverified. Only two survive: the password, with the
 * sign-up code, and the Google or GitHub account being used, when it is what proves the email.
 * `verified` then runs once.
 *
 * On the adapter and not in `databaseHooks.user.update`: those hooks see neither the account
 * (before) nor its previous state (after), and an email can be verified twice.
 */
export function watchEmailVerification(adapter: InternalAdapter, verified: (userId: string) => void): void {
  const { updateUser, updateUserByEmail, findAccountOwnerByKey } = adapter;
  // Better Auth looks up the Google or GitHub account that signs in, stores it, then verifies the
  // email, all within one request: this is how the last step knows which account to keep.
  const usedAccounts = new WeakMap<object, ProviderKey>();
  adapter.findAccountOwnerByKey = (key) => {
    const request = tryGetCurrentAuthEndpointContext();
    if (request) usedAccounts.set(request, key);
    return findAccountOwnerByKey(key);
  };
  async function watched<T>(data: { emailVerified?: unknown }, stored: () => Promise<{ id: string; emailVerified: boolean } | null | undefined>, update: () => Promise<T>): Promise<T> {
    const user = data.emailVerified ? await stored() : null;
    if (!user || user.emailVerified) return update();
    const request = tryGetCurrentAuthEndpointContext();
    await dropUnprovedAccess(adapter, user.id, request?.path, request && usedAccounts.get(request));
    const updated = await update();
    if (updated) verified(user.id);
    return updated;
  }
  adapter.updateUser = (id, data) => watched(data, () => adapter.findUserById(id), () => updateUser(id, data));
  adapter.updateUserByEmail = (email, data) =>
    watched(data, async () => (await adapter.findUserByEmail(email))?.user, () => updateUserByEmail(email, data));
}

const oneLine = (text: string) => escapeSlack(text.replace(/\s+/g, " ").trim().slice(0, 200));

/**
 * Tells GitFacet's Slack channel that a verified account waits for approval. Runs in the background
 * and never throws: signing up must not depend on Slack. Silent without SLACK_BOT_TOKEN, and for
 * someone who already has a workspace, an invitation or an enrollment.
 */
export function notifyPendingAccount(userId: string, adminUrl: string): void {
  if (!slackEnabled()) return;
  void (async () => {
    const account = await getPendingAccount(userId);
    if (!account) return;
    const text = [
      ":hourglass_flowing_sand: *New GitFacet account waiting for approval*",
      `*Name:* ${oneLine(account.name) || "not given"}`,
      `*Email:* ${oneLine(account.email)}`,
      `*Approve:* ${adminUrl}`,
    ].join("\n");
    await postSlackMessage(process.env.REQUEST_ACCESS_SLACK_CHANNEL || FORM_SUBMISSIONS_CHANNEL, text);
  })().catch((error) => console.error("pending account notification:", error instanceof Error ? error.message : String(error)));
}
