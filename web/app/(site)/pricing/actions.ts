"use server";

import { headers } from "next/headers";
import { contactSlackMessage, parseContactForm } from "@/lib/contact";
import { RateLimiter } from "@/lib/rate-limit";
import { FORM_SUBMISSIONS_CHANNEL, postSlackMessage, slackEnabled } from "@/lib/server/slack";

export type ContactState =
  | { status: "idle" }
  | { status: "sent" }
  | { status: "error"; error: string; field?: "email" | "message"; values: { email: string; message: string } };

// Public form: a few requests per address per hour stops a script from flooding the Slack channel.
const perAddress = new RateLimiter(5, 60 * 60_000);

/** "Talk to us" (Business plan): posts the request to the form-submissions Slack channel. */
export async function requestBusinessContact(_prev: ContactState, form: FormData): Promise<ContactState> {
  const parsed = parseContactForm(form);
  // React resets the form after an action: send back what was typed so a failed submit keeps it.
  const values = { email: String(form.get("email") ?? ""), message: String(form.get("message") ?? "") };
  const fail = (error: string, field?: "email" | "message"): ContactState => ({ status: "error", error, field, values });
  if (!parsed.ok) return "spam" in parsed ? { status: "sent" } : fail(parsed.error, parsed.field);

  const address = (await headers()).get("x-forwarded-for")?.split(",")[0]?.trim() || "unknown";
  if (!perAddress.take(address)) return fail("Too many requests. Try again in an hour.");

  if (!slackEnabled()) {
    if (process.env.NODE_ENV !== "production") {
      console.log(`[contact] (development, SLACK_BOT_TOKEN unset, not posted)\n${contactSlackMessage(parsed.request)}`);
      return { status: "sent" };
    }
    console.error("[contact] Business request not posted: SLACK_BOT_TOKEN is missing");
    return fail("We could not send your request. Please try again later.");
  }
  try {
    await postSlackMessage(FORM_SUBMISSIONS_CHANNEL, contactSlackMessage(parsed.request));
  } catch (e) {
    console.error(`[contact] Business request not posted to Slack: ${e instanceof Error ? e.message : "unknown error"}`);
    return fail("We could not send your request. Please try again later.");
  }
  return { status: "sent" };
}
