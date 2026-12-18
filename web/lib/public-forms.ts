import { parseContactForm, contactSlackMessage } from "./contact.ts";
import { parseAccessRequest, slackMessage } from "./request-access.ts";
import { readLimited } from "./internal-api.ts";
import { checkOrigin } from "./org.ts";
import { tooMany, type createRateLimiter } from "./rate-limit.ts";
import { clientIP } from "./client-ip.ts";

type FormKind = "access" | "pricing";
type Dependencies = {
  origin: string | undefined;
  take: ReturnType<typeof createRateLimiter>["take"];
  send: (kind: FormKind, message: string) => Promise<void>;
  log?: (line: string) => void;
};

// Only log fixed diagnostics. Network errors and arbitrary provider messages
// can include submitted data, URLs or credentials.
const slackCodes = new Set([
  "not_authed", "invalid_auth", "account_inactive", "token_revoked", "token_expired", "missing_scope",
  "channel_not_found", "not_in_channel", "is_archived", "no_permission", "restricted_action", "ratelimited",
]);
function deliveryReason(failure: unknown) {
  if (!(failure instanceof Error)) return "unknown";
  if (failure.message === "SLACK_BOT_TOKEN is not set") return "missing_token";
  if (slackCodes.has(failure.message)) return failure.message;
  if (/^HTTP [45][0-9]{2}$/.test(failure.message)) return "http_" + failure.message.slice(5);
  if (failure.name === "TimeoutError") return "timeout";
  if (failure instanceof TypeError) return "network_error";
  return "unknown";
}

const sent = () => Response.json({ status: "sent" });
const error = (status: number, message: string, field?: string) =>
  Response.json({ status: "error", error: message, field }, { status });

/** An HTTP endpoint keeps 429 and Retry-After visible to browsers and proxies. */
export async function submitPublicForm(req: Request, deps: Dependencies) {
  if (!checkOrigin(req.headers.get("origin"), deps.origin)) return error(403, "Invalid origin.");
  if (req.headers.get("content-type")?.split(";")[0].trim().toLowerCase() !== "application/x-www-form-urlencoded")
    return error(415, "Invalid content type.");
  // Up to 5,000 UTF-16 code units, including percent-encoded non-ASCII text.
  const body = await readLimited(req, 64 * 1024);
  if (!body) return error(413, "Request too large.");
  const params = new URLSearchParams(new TextDecoder().decode(body));
  const kind = params.get("form");
  if (kind !== "access" && kind !== "pricing") return error(400, "Invalid form.");
  if (params.get("website")?.trim()) return sent();

  let message: string;
  if (kind === "pricing") {
    const form = new FormData();
    for (const key of ["email", "message"]) form.set(key, params.get(key) ?? "");
    const parsed = parseContactForm(form);
    if (!parsed.ok) return "spam" in parsed ? sent() : error(400, parsed.error, parsed.field);
    message = contactSlackMessage(parsed.request);
  } else {
    const parsed = parseAccessRequest({ email: params.get("email"), reason: params.get("reason") });
    if (!parsed.ok) return error(400, parsed.error);
    message = slackMessage(parsed.request);
  }

  const result = await deps.take(kind, clientIP(req.headers));
  if (!result.allowed) return tooMany(result.retryAfter, {
    status: "error", error: `Too many requests. Try again in ${result.retryAfter} seconds.`,
  });
  try {
    await deps.send(kind, message);
    return sent();
  } catch (failure) {
    (deps.log ?? console.error)(JSON.stringify({ event: "public_form.delivery_failed", form: kind, reason: deliveryReason(failure) }));
    return error(503, "We couldn't record your request. Please try again later.");
  }
}
