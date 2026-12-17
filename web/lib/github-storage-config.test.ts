import test from "node:test";
import assert from "node:assert/strict";
import {
  parseStorageConfig,
  selectStorageShard,
  StoragePoolExhaustedError,
} from "./github-storage-config.ts";
test("storage config parses a pool and bounded options", () => {
  const c = parseStorageConfig({
    NODE_ENV: "test",
    GITHUB_STORAGE_MODE: "github",
    GITHUB_STORAGE_POOL:
      '[{"org":"Acme","installationId":"7","weight":2,"maxRepos":3}]',
    GITHUB_STORAGE_MUTATION_CONCURRENCY: "9",
    GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS: "-2",
    GITHUB_STORAGE_MAX_RETRIES: "99",
  });
  assert.equal(c.shards[0].org, "acme");
  assert.equal(c.shards[0].installationId, 7);
  assert.equal(c.mutationConcurrency, 4);
  assert.equal(c.mutationMinIntervalMs, 0);
  assert.equal(c.maxRetries, 8);
});
test("storage shard selection is weighted and capacity aware", () => {
  const shards = [
    { org: "a", installationId: 1, weight: 1, acceptNew: true },
    { org: "b", installationId: 2, weight: 2, acceptNew: true, maxRepos: 1 },
  ];
  assert.equal(
    selectStorageShard(
      shards,
      new Map([
        [1, 0],
        [2, 0],
      ]),
    ).installationId,
    2,
  );
  assert.throws(
    () => selectStorageShard([{ ...shards[0], acceptNew: false }], new Map()),
    StoragePoolExhaustedError,
  );
});

test("single-shard environment configuration accepts numeric installation ids", () => {
  const config = parseStorageConfig({
    GITHUB_STORAGE_MODE: "github",
    GITHUB_STORAGE_ORG: "Acme",
    GITHUB_STORAGE_INSTALLATION_ID: "12",
  });
  assert.deepEqual(config.shards, [
    { org: "acme", installationId: 12, weight: 1, acceptNew: true },
  ]);
});

test("disabled and production mock modes are explicit", () => {
  assert.equal(parseStorageConfig({}).mode, "disabled");
  assert.throws(
    () =>
      parseStorageConfig({
        NODE_ENV: "production",
        GITHUB_STORAGE_MODE: "mock",
      }),
    /unavailable in production/,
  );
});

test("invalid shard configuration and duplicate shards fail without echoing secrets", () => {
  for (const pool of [
    [{ org: "bad space", installationId: 1 }],
    [{ org: "acme", installationId: 0 }],
    [{ org: "acme", installationId: 1, weight: 0 }],
    [{ org: "acme", installationId: 1, maxRepos: 0 }],
    [
      { org: "acme", installationId: 1 },
      { org: "acme", installationId: 2 },
    ],
    [
      { org: "acme", installationId: 1 },
      { org: "other", installationId: 1 },
    ],
  ]) {
    assert.throws(
      () =>
        parseStorageConfig({
          GITHUB_STORAGE_MODE: "github",
          GITHUB_STORAGE_POOL: JSON.stringify(pool),
          GITHUB_STORAGE_APP_PRIVATE_KEY: "secret-key",
        }),
      (error: unknown) => !String(error).includes("secret-key"),
    );
  }
});

test("capacity and acceptNew are enforced", () => {
  const shards = [
    { org: "acme", installationId: 1, weight: 1, acceptNew: true, maxRepos: 1 },
  ];
  assert.throws(
    () => selectStorageShard(shards, new Map([[1, 1]])),
    StoragePoolExhaustedError,
  );
  assert.throws(
    () => selectStorageShard([{ ...shards[0], acceptNew: false }], new Map()),
    StoragePoolExhaustedError,
  );
});
