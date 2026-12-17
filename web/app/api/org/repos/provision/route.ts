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
  const config = storageConfig();
  return handleProvisionRepoRequest(req, {
    store,
    config,
    storage:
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
        : storageClient(),
    currentSession,
    currentIdentity,
    getOrg,
    isOrgAdmin,
    appUrl: origin,
    issuerUrl: issuer(),
  });
}
