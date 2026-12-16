// `gfct auth login --device`: what the /device page does when the person approves or denies a code.
//
// Better Auth's device authorization flow (RFC 8628, "device authorization grant") is two steps on the
// verification page: the signed-in session first reads the code (`GET /device?user_code=…`), which
// ties the pending request to that account, and only then can it approve or deny it. Approving a code
// nobody has read is refused ("Device code has not been claimed by a verifying session"), so the
// read always happens first here.

type Failure = { status?: number; statusText?: string; message?: string; error?: string; error_description?: string } | null;
type Result = { data?: unknown; error: Failure };

/** The part of the Better Auth browser client this flow uses (`authClient.device`). */
export type DeviceClient = ((args: { query: { user_code: string } }) => Promise<Result>) & {
  approve: (body: { userCode: string }) => Promise<Result>;
  deny: (body: { userCode: string }) => Promise<Result>;
};

export type DeviceDecision = { ok: true } | { ok: false; message: string };

/** Codes are shown upper-case in the terminal; people often type them in lower case or with spaces. */
export function normalizeUserCode(raw: string): string {
  return raw.trim().replace(/\s+/g, "").toUpperCase();
}

/** Reads the code with the signed-in session, then approves or denies it. */
export async function decideDevice(device: DeviceClient, kind: "approve" | "deny", raw: string): Promise<DeviceDecision> {
  const userCode = normalizeUserCode(raw);
  const read = await device({ query: { user_code: userCode } });
  if (read.error) return { ok: false, message: deviceErrorMessage(read.error) };
  const { error } = kind === "approve" ? await device.approve({ userCode }) : await device.deny({ userCode });
  return error ? { ok: false, message: deviceErrorMessage(error) } : { ok: true };
}

const RESTART = "Run gfct auth login --device again to get a new code.";

/** Plain-language message for a device flow error returned by Better Auth. */
export function deviceErrorMessage(err: Failure): string {
  const code = err?.error ?? "";
  const detail = `${err?.error_description ?? ""} ${err?.message ?? ""}`.toLowerCase();
  // First: a 401 is about the session, even when its text says "expired".
  if (err?.status === 401 || code === "unauthorized") return "Your session has ended. Sign in again, then enter the code.";
  if (code === "expired_token" || detail.includes("expired")) return `This code has expired. ${RESTART}`;
  if (detail.includes("already processed")) return `This code has already been used. ${RESTART}`;
  if (code === "access_denied" || err?.status === 403) return `This code is being confirmed by another account. ${RESTART}`;
  if (detail.includes("invalid user code") || code === "invalid_request")
    return "This code is unknown. Check it against the one shown in your terminal, or run gfct auth login --device again.";
  return err?.message || err?.error_description || "Something went wrong. Please try again.";
}
