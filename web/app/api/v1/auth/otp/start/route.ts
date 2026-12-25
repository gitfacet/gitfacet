// POST /api/v1/auth/otp/start: { email, mode?: "signup" | "signin", name? }. Emails a 6-digit code.
import { apiRoute } from "@/lib/server/api-v1-auth";
import { startOtp } from "@/lib/server/api-v1-otp";

export const dynamic = "force-dynamic";

export const POST = (req: Request) => apiRoute(req, () => startOtp(req));
