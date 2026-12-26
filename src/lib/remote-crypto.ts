// Cross-platform ECDSA P-256 helpers matching `src-tauri/vertex-remote/src/crypto.rs` & `protocol.rs`.
// Converts between WebCrypto's raw P1363 (r||s) signatures and ASN.1 DER signatures expected by Rust.

const KEY_STORAGE = "vertex_remote_device_jwk_v1";

function bytesToB64(bytes: Uint8Array): string {
  let bin = "";
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  return btoa(bin);
}

function b64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64.trim());
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export async function sha256Hex(input: string): Promise<string> {
  const data = new TextEncoder().encode(input);
  const digest = await crypto.subtle.digest("SHA-256", data);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

/** Converts IEEE P1363 ECDSA signature (64 bytes r||s) to ASN.1 DER. */
function p1363ToDer(sig: Uint8Array): Uint8Array {
  const encodeInt = (part: Uint8Array): Uint8Array => {
    let start = 0;
    while (start < part.length - 1 && part[start] === 0) start++;
    const slice = part.slice(start);
    const needsPad = (slice[0] & 0x80) !== 0;
    const out = new Uint8Array(2 + slice.length + (needsPad ? 1 : 0));
    out[0] = 0x02;
    out[1] = slice.length + (needsPad ? 1 : 0);
    if (needsPad) {
      out[2] = 0x00;
      out.set(slice, 3);
    } else {
      out.set(slice, 2);
    }
    return out;
  };
  const r = encodeInt(sig.slice(0, 32));
  const s = encodeInt(sig.slice(32, 64));
  const der = new Uint8Array(2 + r.length + s.length);
  der[0] = 0x30;
  der[1] = r.length + s.length;
  der.set(r, 2);
  der.set(s, 2 + r.length);
  return der;
}

/** Converts ASN.1 DER ECDSA signature to IEEE P1363 (64 bytes r||s). */
function derToP1363(der: Uint8Array): Uint8Array {
  let pos = 0;
  if (der[pos++] !== 0x30) throw new Error("Invalid DER sequence");
  pos++; // seq len
  const readInt = (): Uint8Array => {
    if (der[pos++] !== 0x02) throw new Error("Invalid DER integer");
    const len = der[pos++];
    let val = der.slice(pos, pos + len);
    pos += len;
    if (val.length > 32 && val[0] === 0) val = val.slice(val.length - 32);
    const out = new Uint8Array(32);
    out.set(val, 32 - val.length);
    return out;
  };
  const r = readInt();
  const s = readInt();
  const p1363 = new Uint8Array(64);
  p1363.set(r, 0);
  p1363.set(s, 32);
  return p1363;
}

export interface DeviceIdentity {
  deviceId: string;
  pubkeySpkiB64: string;
  privateKey: CryptoKey;
}

export async function getOrCreateDeviceIdentity(): Promise<DeviceIdentity> {
  let deviceId = localStorage.getItem("vertex_remote_device_id");
  if (!deviceId) {
    deviceId = `vertex-app-${crypto.randomUUID()}`;
    localStorage.setItem("vertex_remote_device_id", deviceId);
  }

  const saved = localStorage.getItem(KEY_STORAGE);
  if (saved) {
    try {
      const parsed = JSON.parse(saved);
      const privateKey = await crypto.subtle.importKey(
        "jwk",
        parsed.privateJwk,
        { name: "ECDSA", namedCurve: "P-256" },
        true,
        ["sign"],
      );
      return { deviceId, pubkeySpkiB64: parsed.pubkeySpkiB64, privateKey };
    } catch {
      // regenerate below
    }
  }

  const kp = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  );
  const spki = new Uint8Array(await crypto.subtle.exportKey("spki", kp.publicKey));
  const privateJwk = await crypto.subtle.exportKey("jwk", kp.privateKey);
  const pubkeySpkiB64 = bytesToB64(spki);

  localStorage.setItem(KEY_STORAGE, JSON.stringify({ pubkeySpkiB64, privateJwk }));
  return { deviceId, pubkeySpkiB64, privateKey: kp.privateKey };
}

export async function signCommandEnvelope(
  identity: DeviceIdentity,
  action: string,
  payloadJson = "{}",
) {
  const cmdId = crypto.randomUUID();
  const issuedAtMs = Date.now();
  const expiresAtMs = issuedAtMs + 15_000;
  const payloadHash = await sha256Hex(payloadJson);
  const canonical = `v1|cmd|${cmdId}|1|${identity.deviceId}|${issuedAtMs}|${expiresAtMs}|${action}|${payloadHash}`;
  const rawSig = new Uint8Array(
    await crypto.subtle.sign(
      { name: "ECDSA", hash: "SHA-256" },
      identity.privateKey,
      new TextEncoder().encode(canonical),
    ),
  );
  const derSig = p1363ToDer(rawSig);
  return {
    cmd_id: cmdId,
    protocol_version: 1,
    device_id: identity.deviceId,
    issued_at_ms: issuedAtMs,
    expires_at_ms: expiresAtMs,
    action,
    payload_json: payloadJson,
    signature: bytesToB64(derSig),
  };
}

export async function verifyPcAck(pcPubkeySpkiB64: string, ack: any): Promise<boolean> {
  try {
    const pubKey = await crypto.subtle.importKey(
      "spki",
      b64ToBytes(pcPubkeySpkiB64),
      { name: "ECDSA", namedCurve: "P-256" },
      false,
      ["verify"],
    );
    const dataHash = await sha256Hex(ack.data_json ?? "");
    const canonical = `v1|ack|${ack.cmd_id}|${ack.protocol_version}|${ack.pc_id}|${ack.issued_at_ms}|${ack.ok}|${ack.error_code ?? ""}|${dataHash}`;
    const sigP1363 = derToP1363(b64ToBytes(ack.signature));
    return await crypto.subtle.verify(
      { name: "ECDSA", hash: "SHA-256" },
      pubKey,
      sigP1363,
      new TextEncoder().encode(canonical),
    );
  } catch {
    return false;
  }
}
