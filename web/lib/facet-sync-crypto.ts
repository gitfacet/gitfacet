import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";

function key() {
  const hex = process.env.FACET_SYNC_ENCRYPTION_KEY ?? "";
  if (!/^[a-f0-9]{64}$/i.test(hex)) throw new Error("Sync encryption unavailable");
  return Buffer.from(hex, "hex");
}

// Authenticate the binding too, so ciphertext copied to a different target fails closed.
export function encryptSyncToken(token: string, binding: string) {
  const iv = randomBytes(12);
  const cipher = createCipheriv("aes-256-gcm", key(), iv);
  cipher.setAAD(Buffer.from(binding));
  const data = Buffer.concat([cipher.update(token, "utf8"), cipher.final()]);
  return Buffer.concat([iv, cipher.getAuthTag(), data]);
}

export function decryptSyncToken(value: Buffer, binding: string) {
  const cipher = createDecipheriv("aes-256-gcm", key(), value.subarray(0, 12));
  cipher.setAAD(Buffer.from(binding));
  cipher.setAuthTag(value.subarray(12, 28));
  return Buffer.concat([cipher.update(value.subarray(28)), cipher.final()]).toString("utf8");
}
