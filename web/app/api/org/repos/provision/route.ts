import {
  currentIdentity,
  currentSession,
  getOrg,
  isOrgAdmin,
} from "@/lib/server/session";
import { store } from "@/lib/server/store";
import { publicOrigin } from "@/lib/origin";
import { storageClient, storageConfig } from "@/lib/server/github-storage";
import { handleProvisionRepoRequest } from "@/lib/managed-provisioning";
import { issuer } from "@/lib/issuer";

export const dynamic = "force-dynamic";

export async function POST(req: Request): Promise<Response> {
  const origin = publicOrigin(req);
  let config: ReturnType<typeof storageConfig>;
  let storage: Parameters<typeof handleProvisionRepoRequest>[1]["storage"];
  try {
    config = storageConfig();
    storage =
      config.mode === "disabled"
        ? {
            createPrivateRepo: async () => {
              throw new Error("managed storage is disabled");
            },
            getRepo: async () => {
              throw new Error("managed storage is disabled");
            },
            seedManagedRepoInitialCommit: async () => {
              throw new Error("managed storage is disabled");
            },
          }
        : storageClient();
  } catch {
    return Response.json(
      { error: "unavailable", message: "Managed storage is not configured." },
      { status: 503, headers: { "Cache-Control": "no-store" } },
    );
  }
  return handleProvisionRepoRequest(req, {
    store,
    config,
    storage,
    currentSession,
    currentIdentity,
    getOrg,
    isOrgAdmin,
    appUrl: origin,
    issuerUrl: issuer(),
  });
}
