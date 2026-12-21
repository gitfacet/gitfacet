// The gateway obtains only the authorized repository binding, even during dual provisioning.
import { handleRepoAccessRequest } from "@/lib/internal-api";
import { repoAccessDeps } from "@/lib/server/wiring";

export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  return handleRepoAccessRequest(req, repoAccessDeps(), {
    current: process.env.INTERNAL_API_SECRET,
    previous: process.env.INTERNAL_API_SECRET_PREVIOUS,
  });
}
