import { submitPublicForm } from "@/lib/public-forms";
import { rateLimits } from "@/lib/server/rate-limit";
import { FORM_SUBMISSIONS_CHANNEL, postSlackMessage, slackEnabled } from "@/lib/server/slack";

export async function POST(req: Request) {
  return submitPublicForm(req, {
    origin: process.env.APP_URL || process.env.BETTER_AUTH_URL,
    take: rateLimits().take,
    async send(kind, message) {
      if (kind === "pricing" && process.env.NODE_ENV !== "production" && !slackEnabled()) return;
      const channel = kind === "access" ? process.env.REQUEST_ACCESS_SLACK_CHANNEL : undefined;
      await postSlackMessage(channel || FORM_SUBMISSIONS_CHANNEL, message);
    },
  });
}
