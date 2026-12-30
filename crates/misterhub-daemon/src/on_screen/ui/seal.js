'use strict';
// Proving who we are and keeping what's said private: seal.rs and phones.rs are MisterHUB's side
// of it. Browsers do these sums themselves only for https pages, which this can't be: nobody
// vouches for an address on a home network. tests/settings/run.js checks them against Node's.
const Seal = (() => {
  // ---- SHA-256 and HMAC.

  const K = [];
  const H0 = [];
  for (let n = 2; K.length < 64; n++) {
    let prime = true;
    for (let d = 2; d * d <= n; d++) if (n % d === 0) prime = false;
    if (!prime) continue;
    const part = (x) => ((x - Math.floor(x)) * 2 ** 32) | 0;
    if (H0.length < 8) H0.push(part(Math.sqrt(n)));
    K.push(part(Math.cbrt(n)));
  }
  function sha256(bytes) {
    const len = bytes.length;
    const all = new Uint8Array(((len + 72) >> 6) << 6);
    all.set(bytes);
    all[len] = 0x80;
    const view = new DataView(all.buffer);
    view.setUint32(all.length - 4, len * 8);
    const h = [...H0];
    const w = new Int32Array(64);
    const turn = (x, n) => (x >>> n) | (x << (32 - n));
    for (let at = 0; at < all.length; at += 64) {
      for (let i = 0; i < 64; i++) {
        if (i < 16) w[i] = view.getInt32(at + i * 4);
        else {
          const a = w[i - 15], b = w[i - 2];
          w[i] = w[i - 16] + w[i - 7] + (turn(a, 7) ^ turn(a, 18) ^ (a >>> 3)) + (turn(b, 17) ^ turn(b, 19) ^ (b >>> 10));
        }
      }
      let [a, b, c, d, e, f, g, k] = h;
      for (let i = 0; i < 64; i++) {
        const t1 = (k + (turn(e, 6) ^ turn(e, 11) ^ turn(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i]) | 0;
        const t2 = ((turn(a, 2) ^ turn(a, 13) ^ turn(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) | 0;
        [k, g, f, e, d, c, b, a] = [g, f, e, (d + t1) | 0, c, b, a, (t1 + t2) | 0];
      }
      [a, b, c, d, e, f, g, k].forEach((x, i) => { h[i] = (h[i] + x) | 0; });
    }
    const out = new DataView(new ArrayBuffer(32));
    h.forEach((x, i) => out.setInt32(i * 4, x));
    return new Uint8Array(out.buffer);
  }
  /** HMAC-SHA256 of `text`. The key is always shorter than a block. */
  function mac(key, text) {
    const enc = new TextEncoder();
    const pad = (x) => {
      const b = new Uint8Array(64).fill(x);
      enc.encode(key).forEach((c, i) => { b[i] ^= c; });
      return [...b];
    };
    const inner = sha256(new Uint8Array([...pad(0x36), ...enc.encode(text)]));
    return sha256(new Uint8Array([...pad(0x5c), ...inner]));
  }
  const hex = (bytes) => [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');

  // ---- ChaCha20-Poly1305 (RFC 8439). Phones and computers all keep numbers little end first,
  // as it does.

  const x = new Uint32Array(16);
  function quarter(a, b, c, d) {
    x[a] += x[b]; let t = x[d] ^ x[a]; x[d] = (t << 16) | (t >>> 16);
    x[c] += x[d]; t = x[b] ^ x[c]; x[b] = (t << 12) | (t >>> 20);
    x[a] += x[b]; t = x[d] ^ x[a]; x[d] = (t << 8) | (t >>> 24);
    x[c] += x[d]; t = x[b] ^ x[c]; x[b] = (t << 7) | (t >>> 25);
  }
  /** The 64 bytes for block `s[12]`, left in `x`. */
  function block(s) {
    x.set(s);
    for (let i = 0; i < 10; i++) {
      quarter(0, 4, 8, 12); quarter(1, 5, 9, 13); quarter(2, 6, 10, 14); quarter(3, 7, 11, 15);
      quarter(0, 5, 10, 15); quarter(1, 6, 11, 12); quarter(2, 7, 8, 13); quarter(3, 4, 9, 14);
    }
    for (let i = 0; i < 16; i++) x[i] += s[i];
  }
  /** `bytes` with the key's stream over them, from block 1 on: the same there and back. */
  function cross(s, bytes) {
    const words = new Uint32Array(Math.ceil(bytes.length / 64) * 16);
    const out = new Uint8Array(words.buffer, 0, bytes.length);
    out.set(bytes);
    for (let at = 0; at < words.length; at += 16) {
      s[12] = 1 + at / 16;
      block(s);
      for (let i = 0; i < 16; i++) words[at + i] ^= x[i];
    }
    return out;
  }

  /** The tag for `bytes`, already crossed. */
  function tag(s, bytes) {
    s[12] = 0;
    block(s);
    // Numbers of 132 bits, as six of 22: small enough that no sum below goes past 2^53.
    const SIZE = 2 ** 22, LOW = SIZE - 1;
    const split = (a, b, c, d) => [
      a & LOW, ((a >>> 22) | (b << 10)) & LOW, ((b >>> 12) | (c << 20)) & LOW,
      (c >>> 2) & LOW, ((c >>> 24) | (d << 8)) & LOW, d >>> 14];
    const r = split(x[0] & 0x0fffffff, x[1] & 0x0ffffffc, x[2] & 0x0ffffffc, x[3] & 0x0ffffffc);
    const plus = [x[4], x[5], x[6], x[7]];
    // Then come the lengths: of what's said in the open along with it, which is nothing, and of this.
    const words = new Uint32Array(Math.ceil(bytes.length / 16) * 4 + 4);
    new Uint8Array(words.buffer).set(bytes);
    words[words.length - 2] = bytes.length;
    const h = [0, 0, 0, 0, 0, 0];
    const sum = [0, 0, 0, 0, 0, 0];
    for (let at = 0; at < words.length; at += 4) {
      split(words[at], words[at + 1], words[at + 2], words[at + 3]).forEach((m, i) => { h[i] += m; });
      h[5] += 2 ** 18;
      for (let i = 0; i < 6; i++) {
        sum[i] = 0;
        // 2^132 is 20 more than a multiple of 2^130 - 5.
        for (let j = 0; j < 6; j++) sum[i] += h[j] * (j <= i ? r[i - j] : 20 * r[6 + i - j]);
      }
      let carry = 0;
      for (let i = 0; i < 6; i++) {
        const v = sum[i] + carry;
        carry = Math.floor(v / SIZE);
        h[i] = v - carry * SIZE;
      }
      h[0] += carry * 20;
      carry = Math.floor(h[0] / SIZE);
      h[0] -= carry * SIZE;
      h[1] += carry;
    }
    const whole = (parts, bits) => parts.reduceRight((n, p) => (n << bits) + BigInt(p), 0n);
    let n = (whole(h, 22n) % ((1n << 130n) - 5n)) + whole(plus, 32n);
    const out = new Uint8Array(16);
    for (let i = 0; i < 16; i++) { out[i] = Number(n & 255n); n >>= 8n; }
    return out;
  }

  /** One way of a connection: `key` is 32 bytes, and messages count from 0. */
  function way(key) {
    const s = new Uint32Array(16);
    s.set([0x61707865, 0x3320646e, 0x79622d32, 0x6b206574]);
    s.set(new Uint32Array(key.slice().buffer), 4);
    let count = 0;
    const next = () => { s[14] = count; s[15] = Math.floor(count / 2 ** 32); count++; };
    return {
      seal(plain) {
        next();
        const body = cross(s, plain);
        const out = new Uint8Array(body.length + 16);
        out.set(body);
        out.set(tag(s, body), body.length);
        return out;
      },
      /** What's in it, or null when it isn't the next message or somebody touched it. */
      open(sealed) {
        next();
        if (sealed.length < 16) return null;
        const body = sealed.subarray(0, -16);
        const theirs = sealed.subarray(-16);
        if (tag(s, body).reduce((d, b, i) => d | (b ^ theirs[i]), 0)) return null;
        return cross(s, body);
      },
    };
  }

  return {
    way,
    /** A random number, for the other side to answer. */
    number: () => hex(crypto.getRandomValues(new Uint8Array(16))),
    /** That we have `key`, for the numbers of `both` sides. */
    proof: (key, both) => hex(mac(key, `MisterHUB page ${both}`)),
    /** The key to go on with after an invitation's. */
    ownKey: (key, both) => hex(mac(key, `MisterHUB phone ${both}`)).slice(0, 32),
    /** The keys for this connection: `to` the page and `from` it. */
    session: (key, both) => ({ to: mac(key, `MisterHUB to page ${both}`), from: mac(key, `MisterHUB from page ${both}`) }),
    /** `j` as bytes, made up to a round length so that doesn't tell which key was pressed. */
    pack(j) {
      const text = new TextEncoder().encode(JSON.stringify(j));
      const out = new Uint8Array(Math.ceil(text.length / 64) * 64).fill(32);
      out.set(text);
      return out;
    },
  };
})();
