import "server-only";
import { DEFAULT_REQUEST_ACCESS_CHANNEL } from "@/lib/request-access";

/** Slack channel that receives website form submissions (#form-submissions). */
export const FORM_SUBMISSIONS_CHANNEL = DEFAULT_REQUEST_ACCESS_CHANNEL;

/** True when SLACK_BOT_TOKEN is set: form submissions can be posted to Slack. */
export const slackEnabled = () => !!process.env.SLACK_BOT_TOKEN;

/**
 * Posts one message with the GitFacet bot (SLACK_BOT_TOKEN, scope chat:write). Throws with Slack's
 * error code (never the token) when the token is missing or Slack refuses the message.
 */
export async function postSlackMessage(channel: string, text: string): Promise<void> {
  const token = process.env.SLACK_BOT_TOKEN;
  if (!token) throw new Error("SLACK_BOT_TOKEN is not set");
  const res = await fetch("https://slack.com/api/chat.postMessage", {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json; charset=utf-8" },
    body: JSON.stringify({ channel, text, unfurl_links: false, unfurl_media: false }),
    signal: AbortSignal.timeout(10_000),
  });
  const body = (await res.json().catch(() => null)) as { ok?: boolean; error?: string } | null;
  if (!res.ok || !body?.ok) throw new Error(body?.error || `HTTP ${res.status}`);
}
