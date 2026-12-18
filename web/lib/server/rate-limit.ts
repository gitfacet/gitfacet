import "server-only";
import { createRateLimiter } from "@/lib/rate-limit";
import { pgPool } from "./db";
import { requireEnv } from "./env";

let shared: ReturnType<typeof createRateLimiter> | undefined;

// Resolve at request time. The standalone build runs without secrets.
export function rateLimits() {
  return shared ??= createRateLimiter({ db: pgPool, secret: requireEnv("BETTER_AUTH_SECRET") });
}
