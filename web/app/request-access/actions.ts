"use server";

import { headers } from "next/headers";
import { RateLimiter } from "@/lib/rate-limit";
import { DEFAULT_REQUEST_ACCESS_CHANNEL, parseAccessRequest, slackMessage } from "@/lib/request-access";

export type RequestAccessState = { status: "idle" | "sent" } | { status: "error"; error: string };

// Public form: bound the number of Slack posts per address (per web replica).
const perAddress = new RateLimiter(5, 10 * 60_000);

/** Posts one access request to the form-submissions Slack channel. */
export async function requestAccess(_prev: RequestAccessState, form: FormData): Promise<RequestAccessState> {
  // Honeypot: hidden from people, filled in by bots. Answer as if it worked.
  if (form.get("website")) return { status: "sent" };

  const parsed = parseAccessRequest({ email: form.get("email"), reason: form.get("reason") });
  if (!parsed.ok) return { status: "error", error: parsed.error };

  const address = (await headers()).get("x-forwarded-for")?.split(",")[0]?.trim() || "unknown";
  if (!perAddress.take(address)) return { status: "error", error: "Too many requests. Please try again in a few minutes." };

  const token = process.env.SLACK_BOT_TOKEN;
  if (!token) {
    console.error("request-access: SLACK_BOT_TOKEN is missing");
    return { status: "error", error: "We couldn't record your request. Please try again later." };
  }
  try {
    const res = await fetch("https://slack.com/api/chat.postMessage", {
      method: "POST",
      headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json; charset=utf-8" },
      body: JSON.stringify({
        channel: process.env.REQUEST_ACCESS_SLACK_CHANNEL || DEFAULT_REQUEST_ACCESS_CHANNEL,
        text: slackMessage(parsed.request),
        unfurl_links: false,
        unfurl_media: false,
      }),
      signal: AbortSignal.timeout(10_000),
    });
    const body = (await res.json().catch(() => null)) as { ok?: boolean; error?: string } | null;
    if (!res.ok || !body?.ok) throw new Error(body?.error || `HTTP ${res.status}`);
  } catch (err) {
    console.error("request-access: Slack post failed", err instanceof Error ? err.message : "");
    return { status: "error", error: "We couldn't record your request. Please try again later." };
  }
  return { status: "sent" };
}
