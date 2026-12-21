import { blake2b } from "@noble/hashes/blake2.js";
import nacl from "tweetnacl";

/** Libsodium-compatible crypto_box_seal. The caller supplies GitHub's base64 public key. */
export function sealSecret(publicKeyBase64: string, plaintext: string | Uint8Array): string {
  const raw = decodeBase64(publicKeyBase64);
  if (raw.length !== nacl.box.publicKeyLength) throw new Error("invalid GitHub public key");
  const recipient = new Uint8Array(raw);
  const ephemeral = nacl.box.keyPair();
  const nonce = blake2b(concat(ephemeral.publicKey, recipient), { dkLen: 24 });
  const shared = nacl.box.before(recipient, ephemeral.secretKey);
  const message = typeof plaintext === "string" ? new TextEncoder().encode(plaintext) : plaintext;
  const ciphertext = nacl.secretbox(message, nonce, shared);
  return encodeBase64(concat(ephemeral.publicKey, ciphertext));
}

function concat(a: Uint8Array, b: Uint8Array): Uint8Array {
  const out = new Uint8Array(a.length + b.length);
  out.set(a);
  out.set(b, a.length);
  return out;
}

function decodeBase64(value: string): Uint8Array {
  if (typeof atob === "function") {
    const text = atob(value);
    return Uint8Array.from(text, (c) => c.charCodeAt(0));
  }
  return new Uint8Array(Buffer.from(value, "base64"));
}

function encodeBase64(value: Uint8Array): string {
  if (typeof btoa === "function") {
    let text = "";
    for (const byte of value) text += String.fromCharCode(byte);
    return btoa(text);
  }
  return Buffer.from(value).toString("base64");
}
