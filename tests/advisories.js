// Looks every crate in Cargo.lock up in OSV (https://osv.dev), which has RustSec's and GitHub's
// security advisories, and fails when one has an advisory that isn't accounted for below.
//
//   node tests/advisories.js
'use strict';
const fs = require('fs');
const path = require('path');

/** Advisories that don't touch MisterHUB, and why. One no longer found is reported, to be removed. */
const FINE = {
  'RUSTSEC-2023-0071': 'rsa: about private keys. MisterHUB only checks Node.js\'s public signatures (plugins/install.rs).',
  'RUSTSEC-2026-0387': 'crypto-bigint: about secret numbers. As above, there are none.',
  'RUSTSEC-2026-0620': 'curve25519-dalek: only its AVX-512 code, which has to be asked for when building.',
  'RUSTSEC-2026-0192': 'ttf-parser: no longer maintained, with no known hole. It reads the font for key titles.',
};

async function ask(url, body) {
  for (let left = 3; ; left--) {
    try {
      const r = await fetch(url, body && { method: 'POST', body: JSON.stringify(body) });
      if (!r.ok) throw new Error(`${url} answered ${r.status}`);
      return await r.json();
    } catch (e) {
      if (left <= 1) throw e;
      await new Promise((done) => setTimeout(done, 3000));
    }
  }
}

(async () => {
  const lock = fs.readFileSync(path.join(__dirname, '..', 'Cargo.lock'), 'utf8').replace(/\r/g, '');
  const crates = [...lock.matchAll(/^name = "(.+)"\nversion = "(.+)"\nsource = /gm)].map((m) => ({ name: m[1], version: m[2] }));
  if (crates.length < 50) throw new Error(`only ${crates.length} crates read from Cargo.lock`);
  const { results } = await ask('https://api.osv.dev/v1/querybatch', {
    queries: crates.map(({ name, version }) => ({ package: { name, ecosystem: 'crates.io' }, version })),
  });
  if (results.length !== crates.length) throw new Error('OSV left some crates out');
  const seen = new Set();
  let bad = 0;
  for (const [i, { vulns = [] }] of results.entries()) {
    for (const { id } of vulns) {
      const about = await ask(`https://api.osv.dev/v1/vulns/${id}`);
      // The same hole goes by RustSec's and GitHub's numbers.
      const known = [id, ...(about.aliases || [])].find((x) => FINE[x]);
      if (known) { seen.add(known); continue; }
      bad += 1;
      console.log(`${crates[i].name} ${crates[i].version}: ${about.summary || id}\n  https://osv.dev/vulnerability/${id}`);
    }
  }
  for (const id of Object.keys(FINE)) if (!seen.has(id)) console.log(`${id} is no longer found: take it out of tests/advisories.js`);
  console.log(`${crates.length} crates looked up, ${bad} advisories to look at, ${seen.size} known not to matter here`);
  process.exitCode = bad ? 1 : 0;
})().catch((e) => { console.error(e.message || e); process.exitCode = 1; });
