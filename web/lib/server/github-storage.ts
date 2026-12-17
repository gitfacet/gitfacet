import "server-only";
import { parseStorageConfig } from "@/lib/github-storage-config";
import {
  createMockStorageBackend,
  createStorageClient,
  createStorageTokenProvider,
  InstallationMutationQueue,
} from "@/lib/github-storage";
import { parsePrivateKey } from "@/lib/github-app";
import type { StorageTokenProvider } from "@/lib/github-storage";

type StorageBackend =
  | ReturnType<typeof createStorageClient>
  | ReturnType<typeof createMockStorageBackend>;
let cached: StorageBackend | null = null;
let tokenCache: StorageTokenProvider | null = null;
let mockBackend: ReturnType<typeof createMockStorageBackend> | null = null;

export function storageConfig() {
  return parseStorageConfig(process.env);
}

/** Returns the process-wide managed-storage token provider. */
export function storageTokens(): StorageTokenProvider {
  if (tokenCache) return tokenCache;
  const cfg = storageConfig();
  if (cfg.mode === "disabled") throw new Error("managed storage is disabled");
  if (cfg.mode === "mock") {
    mockBackend ??= createMockStorageBackend();
    tokenCache = mockBackend.tokens;
    return tokenCache;
  }
  if (!cfg.appId || !cfg.privateKey)
    throw new Error("managed storage is not configured");
  tokenCache = createStorageTokenProvider({
    appId: cfg.appId,
    privateKey: () => parsePrivateKey(cfg.privateKey!),
    apiUrl: process.env.GITHUB_API_URL,
    fetch,
  });
  return tokenCache;
}

/** Returns the process-wide managed-storage repository client. */
export function storageClient(): StorageBackend {
  if (cached) return cached;
  const cfg = storageConfig();
  if (cfg.mode === "mock") {
    mockBackend ??= createMockStorageBackend();
    cached = mockBackend;
  } else if (cfg.mode === "github") {
    cached = createStorageClient({
      tokens: storageTokens(),
      apiUrl: process.env.GITHUB_API_URL,
      queue: new InstallationMutationQueue({
        concurrency: cfg.mutationConcurrency,
        minIntervalMs: cfg.mutationMinIntervalMs,
      }),
      maxRetries: cfg.maxRetries,
    });
  } else {
    throw new Error("managed storage is disabled");
  }
  return cached;
}
