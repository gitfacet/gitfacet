// POST /api/v1/auth/otp/verify: { email, code, name? }. Exchanges the emailed code for a one-hour token.
import { apiRoute } from "@/lib/server/api-v1-auth";
import { verifyOtp } from "@/lib/server/api-v1-otp";

export const dynamic = "force-dynamic";

export const POST = (req: Request) => apiRoute(req, () => verifyOtp(req));
