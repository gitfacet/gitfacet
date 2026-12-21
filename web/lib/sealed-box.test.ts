import test from "node:test";
import assert from "node:assert/strict";
import nacl from "tweetnacl";
import { blake2b } from "@noble/hashes/blake2.js";
import { sealSecret } from "./ci-runners.ts";

test("browser sealed boxes unseal with the NaCl crypto_box_seal construction", () => {
  const recipient = nacl.box.keyPair();
  const encoded = sealSecret(Buffer.from(recipient.publicKey).toString("base64"), "round-trip");
  const bytes = Uint8Array.from(Buffer.from(encoded, "base64"));
  const ephemeral = bytes.slice(0, 32);
  const shared = nacl.box.before(ephemeral, recipient.secretKey);
  const nonce = blake2b(new Uint8Array([...ephemeral, ...recipient.publicKey]), { dkLen: 24 });
  const plain = nacl.secretbox.open(bytes.slice(32), nonce, shared);
  assert.equal(new TextDecoder().decode(plain!), "round-trip");
});
