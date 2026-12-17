export type StorageMode = "github" | "mock" | "disabled";

export type StorageShard = {
  org: string;
  installationId: number;
  weight: number;
  acceptNew: boolean;
  maxRepos?: number;
};

/** Raised when every configured storage shard is unavailable for new repositories. */
export class StoragePoolExhaustedError extends Error {
  constructor() {
    super("managed storage pool exhausted");
    this.name = "StoragePoolExhaustedError";
  }
}

export type StorageConfig = {
  mode: StorageMode;
  appId?: string;
  privateKey?: string;
  shards: StorageShard[];
  pool?: StorageShard[];
  mutationConcurrency: number;
  mutationMinIntervalMs: number;
  maxRetries: number;
};

const ORG_RE = /^[a-z0-9][a-z0-9_-]{0,38}$/;

function bounded(
  raw: string | undefined,
  fallback: number,
  min: number,
  max: number,
  name: string,
): number {
  if (raw == null || raw === "") return fallback;
  const value = Number(raw);
  if (!Number.isFinite(value)) throw new Error(`${name} must be a number`);
  return Math.min(max, Math.max(min, Math.trunc(value)));
}

function parseShard(raw: unknown): StorageShard {
  if (!raw || typeof raw !== "object")
    throw new Error("GITHUB_STORAGE_POOL entries must be objects");
  const value = raw as Record<string, unknown>;
  const org = typeof value.org === "string" ? value.org.toLowerCase() : "";
  if (!ORG_RE.test(org)) throw new Error("invalid storage organization");
  const installationId =
    typeof value.installationId === "number" ||
    typeof value.installationId === "string"
      ? Number(value.installationId)
      : Number.NaN;
  if (!Number.isSafeInteger(installationId) || installationId <= 0)
    throw new Error("storage installationId must be a positive integer");
  const weight = value.weight == null ? 1 : Number(value.weight);
  if (!Number.isFinite(weight) || weight <= 0)
    throw new Error("storage shard weight must be positive");
  const maxRepos = value.maxRepos == null ? undefined : Number(value.maxRepos);
  if (maxRepos != null && (!Number.isSafeInteger(maxRepos) || maxRepos <= 0))
    throw new Error("storage shard maxRepos must be positive");
  return {
    org,
    installationId,
    weight,
    acceptNew: value.acceptNew !== false,
    ...(maxRepos == null ? {} : { maxRepos }),
  };
}

/** Parses the managed GitHub storage environment configuration. */
export function parseStorageConfig(
  env: Record<string, string | undefined> = process.env,
): StorageConfig {
  // Bracket notation preserves literal `"GITHUB_STORAGE_*"` tokens so infra/tests/service-env.py detects every variable read here.
  const storageModeRaw = env["GITHUB_STORAGE_MODE"];
  const storageAppId = env["GITHUB_STORAGE_APP_ID"];
  const storagePrivateKey = env["GITHUB_STORAGE_APP_PRIVATE_KEY"];
  const storageOrg = env["GITHUB_STORAGE_ORG"];
  const storageInstallationId = env["GITHUB_STORAGE_INSTALLATION_ID"];
  const storagePool = env["GITHUB_STORAGE_POOL"];

  const configured = Boolean(
    storageAppId ||
    storagePrivateKey ||
    storagePool ||
    storageOrg ||
    storageInstallationId,
  );
  const rawMode = storageModeRaw;
  const mode: StorageMode =
    rawMode == null || rawMode === ""
      ? configured
        ? "github"
        : "disabled"
      : (rawMode as StorageMode);
  if (!(["github", "mock", "disabled"] as string[]).includes(mode))
    throw new Error("GITHUB_STORAGE_MODE must be github, mock, or disabled");
  if (mode === "mock" && env.NODE_ENV === "production")
    throw new Error("mock storage is unavailable in production");

  const shards: StorageShard[] = [];
  if (storagePool) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(storagePool);
    } catch {
      throw new Error("GITHUB_STORAGE_POOL must be valid JSON");
    }
    if (!Array.isArray(parsed))
      throw new Error("GITHUB_STORAGE_POOL must be a JSON array");
    for (const item of parsed) shards.push(parseShard(item));
  } else if (storageOrg || storageInstallationId) {
    if (!storageOrg || !storageInstallationId)
      throw new Error(
        "GITHUB_STORAGE_ORG and GITHUB_STORAGE_INSTALLATION_ID are required together",
      );
    shards.push(
      parseShard({
        org: storageOrg,
        installationId: storageInstallationId,
      }),
    );
  }

  const seenOrgs = new Set<string>();
  const seenInstallations = new Set<number>();
  for (const shard of shards) {
    if (seenOrgs.has(shard.org) || seenInstallations.has(shard.installationId))
      throw new Error("duplicate storage shard");
    seenOrgs.add(shard.org);
    seenInstallations.add(shard.installationId);
  }
  if (mode === "github" && shards.length === 0)
    throw new Error("GitHub storage requires a configured shard");
  return {
    mode,
    pool: shards,
    appId: storageAppId || undefined,
    privateKey: storagePrivateKey || undefined,
    shards,
    mutationConcurrency: bounded(
      env["GITHUB_STORAGE_MUTATION_CONCURRENCY"],
      1,
      1,
      4,
      "GITHUB_STORAGE_MUTATION_CONCURRENCY",
    ),
    mutationMinIntervalMs: bounded(
      env["GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS"],
      1000,
      0,
      60000,
      "GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS",
    ),
    maxRetries: bounded(
      env["GITHUB_STORAGE_MAX_RETRIES"],
      4,
      0,
      8,
      "GITHUB_STORAGE_MAX_RETRIES",
    ),
  };
}

/** Selects the least-loaded eligible shard using weighted least-connections. */
export function selectStorageShard(
  shards: StorageShard[],
  counts: Map<number, number>,
): StorageShard {
  const eligible = shards.filter(
    (shard) =>
      shard.acceptNew !== false &&
      (shard.maxRepos == null ||
        (counts.get(shard.installationId) ?? 0) < shard.maxRepos),
  );
  if (eligible.length === 0) throw new StoragePoolExhaustedError();
  return eligible.slice().sort((a, b) => {
    const aLoad = ((counts.get(a.installationId) ?? 0) + 1) / a.weight;
    const bLoad = ((counts.get(b.installationId) ?? 0) + 1) / b.weight;
    return (
      aLoad - bLoad ||
      a.installationId - b.installationId ||
      a.org.localeCompare(b.org)
    );
  })[0];
}

export const parseGithubStorageConfig = parseStorageConfig;
export const parseGitHubStorageConfig = parseStorageConfig;
