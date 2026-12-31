// Tests of the Settings window, in a browser with a made-up MisterHUB behind it (mock.js), and
// of the hub on screen and on phones (hub-mock.js).
//
//   node tests/settings/run.js            run them (Node 22 or later, and Chrome or Edge)
//   node tests/settings/run.js --serve    only serve the page, to look at: ?lang=de, ?tour, ?faders
//
// BROWSER names the browser to use, if it isn't in one of the usual places.
'use strict';
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const crypto = require('node:crypto');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const vm = require('node:vm');

const SRC = path.join(__dirname, '../../crates/misterhub-daemon/src');
const LANGUAGES = fs.readdirSync(path.join(SRC, 'i18n')).filter((f) => f.endsWith('.json')).map((f) => path.basename(f, '.json'));

/* ---------------------------------------------------------------- the page */

const SOLID = JSON.parse(fs.readFileSync(path.join(SRC, 'icons/solid.json'), 'utf8'));
const icons = [...fs.readFileSync(path.join(SRC, 'icons.rs'), 'utf8').matchAll(/c\(\s*"([\w-]+)",\s*0x([0-9A-Fa-f]+),\s*"([\w:-]+)"/g)]
  .map((m) => ({ name: m[1], windows: m[2].toUpperCase(), tabler: m[3], solid: SOLID[m[1]] || null }));

const FILES = {
  '/': () => ['text/html', fs.readFileSync(path.join(SRC, 'settings/ui/index.html'), 'utf8')
    .replace('<script src="app.js">', '<script src="mock.js"></script><script src="app.js">')],
  '/app.js': () => ['text/javascript', fs.readFileSync(path.join(SRC, 'settings/ui/app.js'))],
  '/app.css': () => ['text/css', fs.readFileSync(path.join(SRC, 'settings/ui/app.css'))],
  '/mock.js': () => ['text/javascript', `window.__common = ${JSON.stringify(icons)};\nwindow.__solid = ${JSON.stringify(SOLID)};\n${fs.readFileSync(path.join(__dirname, 'mock.js'), 'utf8')}`],
  ...Object.fromEntries(LANGUAGES.map((l) => [`/i18n/${l}.json`, () => ['application/json', fs.readFileSync(path.join(SRC, `i18n/${l}.json`))]])),
};

/** The page of the hub on screen, which has a server of its own as in MisterHUB. */
const HUB_FILES = {
  '/': () => ['text/html', fs.readFileSync(path.join(SRC, 'on_screen/ui/index.html'), 'utf8')
    .replace('<script src="/app.js">', '<script src="/mock.js"></script><script src="/app.js">')],
  '/app.js': () => ['text/javascript', fs.readFileSync(path.join(SRC, 'on_screen/ui/app.js'))],
  '/seal.js': () => ['text/javascript', fs.readFileSync(path.join(SRC, 'on_screen/ui/seal.js'))],
  '/app.css': () => ['text/css', fs.readFileSync(path.join(SRC, 'on_screen/ui/app.css'))],
  '/mock.js': () => ['text/javascript', fs.readFileSync(path.join(__dirname, 'hub-mock.js'))],
  '/words.json': () => ['application/json', '{"language":"en","words":{}}'],
  '/icon.png': () => ['image/png', Buffer.alloc(0)],
};
/** As strict as MisterHUB's own: a script or style in the page itself is an error. */
const HUB_POLICY = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'";

function serve(port, files = FILES, policy = null) {
  const server = http.createServer((q, r) => {
    const file = files[new URL(q.url, 'http://x').pathname];
    if (!file) { r.writeHead(404); r.end(); return; }
    const [type, body] = file();
    r.writeHead(200, { 'content-type': type, 'cache-control': 'no-store', ...(policy ? { 'content-security-policy': policy } : {}) });
    r.end(body);
  });
  return new Promise((done) => { server.listen(port, '127.0.0.1', () => done(server)); });
}

/* ------------------------------------------------------------- the browser */

function browserPath() {
  const w = (dir, p) => (process.env[dir] ? path.join(process.env[dir], p) : null);
  const found = [
    process.env.BROWSER,
    w('ProgramFiles', 'Google/Chrome/Application/chrome.exe'), w('ProgramFiles(x86)', 'Microsoft/Edge/Application/msedge.exe'),
    '/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser', '/usr/bin/microsoft-edge',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  ].find((p) => p && fs.existsSync(p));
  if (!found) throw new Error('No Chrome or Edge found: set BROWSER to one.');
  return found;
}

const sleep = (ms) => new Promise((r) => { setTimeout(r, ms); });

/** A browser of its own, with nothing of the person's in it. */
async function openBrowser() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'misterhub-settings-test-'));
  const child = spawn(browserPath(), [
    // A test machine's own sandbox gets in the way of the browser's; the only page is ours.
    ...(process.env.CI ? ['--no-sandbox'] : []),
    '--headless=new', '--remote-debugging-port=0', `--user-data-dir=${dir}`, '--no-first-run', '--window-size=1240,800', 'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe'] });
  let said = '';
  let gone = '';
  child.stderr.on('data', (d) => { said = (said + d).slice(-2000); });
  child.on('error', (e) => { gone = `: ${e.message}`; });
  child.on('exit', (code, signal) => { gone = `: it quit (${signal || code})`; });
  const portFile = path.join(dir, 'DevToolsActivePort');
  let address;
  for (let i = 0; !address; i++) {
    // The first start on a test machine takes a while: up to 20 seconds and more.
    if (gone || i > 900) {
      child.kill();
      throw new Error(`the browser didn’t start${gone}\n${said}`);
    }
    await sleep(100);
    try {
      const port = fs.readFileSync(portFile, 'utf8').split('\n')[0];
      address = (await (await fetch(`http://127.0.0.1:${port}/json/version`)).json()).webSocketDebuggerUrl;
    } catch { /* not yet */ }
  }
  const ws = new WebSocket(address);
  await new Promise((r) => { ws.onopen = r; });
  const waiting = new Map();
  const sessions = new Map();
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id) {
      const answer = waiting.get(m.id);
      waiting.delete(m.id);
      // An answer nothing asked for is left alone.
      if (typeof answer === 'function') answer(m);
      return;
    }
    const errors = sessions.get(m.sessionId);
    if (!errors) return;
    if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
    if (m.method === 'Runtime.consoleAPICalled' && m.params.type === 'error') errors.push(m.params.args.map((a) => a.value ?? a.description).join(' '));
  };
  let id = 0;
  const send = (method, params = {}, sessionId = undefined) => new Promise((done, fail) => {
    waiting.set(++id, (m) => (m.error ? fail(new Error(m.error.message)) : done(m.result)));
    ws.send(JSON.stringify({ id, method, params, sessionId }));
  });
  return {
    /** A page that shares nothing with the others, as in a private window. */
    async page() {
      const { browserContextId } = await send('Target.createBrowserContext');
      const { targetId } = await send('Target.createTarget', { url: 'about:blank', browserContextId });
      const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
      const errors = [];
      sessions.set(sessionId, errors);
      await send('Page.enable', {}, sessionId);
      await send('Runtime.enable', {}, sessionId);
      return { errors, send: (method, params) => send(method, params, sessionId), close: () => send('Target.disposeBrowserContext', { browserContextId }) };
    },
    async close() {
      const gone = new Promise((r) => { child.once('exit', r); });
      await send('Browser.close').catch(() => {});
      await Promise.race([gone, sleep(3000)]);
      child.kill();
      // The browser may hold on to its folder for a moment.
      fs.rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    },
  };
}

/* --------------------------------------------------------------- the tests */

/** Runs in the page: what the tests share. */
function helpers() {
  window.settle = async () => { for (let i = 0; i < 2; i++) await new Promise((r) => { setTimeout(r, 15); }); };
  window.until = async (what, says) => {
    for (let i = 0; i < 200; i++) { if (what()) return; await new Promise((r) => { setTimeout(r, 20); }); }
    throw new Error(`waited too long: ${says}`);
  };
  window.same = (a, b, what) => {
    const [x, y] = [JSON.stringify(a), JSON.stringify(b)];
    if (x !== y) throw new Error(`${what}: ${x}, not ${y}`);
  };
  /** Controls the keyboard or a screen reader can't tell apart: those without a name. */
  window.nameless = (root) => [...root.querySelectorAll('button, input, select, textarea, [role=radiogroup], [role=dialog]')].filter((el) => {
    if (el.type === 'hidden' || el.closest('[hidden]')) return false;
    const by = el.getAttribute('aria-labelledby');
    if (/\b(null|undefined)\b/.test(el.getAttribute('aria-label') || '')) return true;
    return !(el.getAttribute('aria-label') || el.title || (by && document.getElementById(by)) || el.labels?.length
      || (el.matches('button') && el.textContent.trim()) || el.matches('[role=dialog]'));
  }).map((el) => el.outerHTML.slice(0, 160));
  /** Everywhere there is to go: each kind of control, each settings page, each kind of action. */
  window.everywhere = async (visit) => {
    commit((d) => { d.obs = {}; d.streamlabs = {}; d.twitch = { client_id: 'abc' }; d.discord = { client_id: '123' }; d.home_assistant = { url: 'http://ha.local:8123' }; d.on_screen = { phones: true }; d.claude = { enabled: true, answer: true }; });
    for (const [t] of SHEETS) { select({ t }); await settle(); await visit(`the ${t} page`); }
    select({ t: 'plugins' });
    await until(() => S.catalog?.length, 'the catalog');
    for (const e of [...S.catalog, { ...S.catalog[1], newer: false }]) {
      catalogPlugin(e);
      await visit(`the plugin ${e.uuid}`);
      document.querySelector('#modal .buttons .btn').click();
    }
    window.__catalog = [...S.catalog, { ...S.catalog[1], uuid: 'com.added', newer: false }];
    browseCatalog();
    await until(() => document.querySelector('#modal .gallery'), 'the plugins');
    await visit('the plugins to add');
    window.__catalog = null;
    document.querySelector('#modal .buttons .btn').click();
    select({ t: 'none' });
    for (const sel of [{ t: 'none' }, { t: 'keypad' }, { t: 'base' }, { t: 'key', i: 3 }, { t: 'dial' }, { t: 'knob', pos: 'left' }, { t: 'wheel', side: 'left' }]) {
      select({ t: 'none' });
      if (sel.t !== 'none') select(sel);
      await visit(`the ${sel.t}`);
    }
    commit(() => { P().dial.menu = [...newMenu(), {}]; });
    select({ t: 'none' });
    select({ t: 'dial' });
    await visit('the dial with a menu');
    commit(() => { delete P().dial.menu; });
    for (const fresh of [false, true]) {
      browseIdeas(fresh);
      await until(() => document.querySelector('.ideas'), 'the ideas');
      await visit(`the ideas${fresh ? ' for a new profile' : ''}`);
      document.querySelector('#modal .buttons .btn').click();
    }
    const actions = ACTIONS.map(([t]) => defaultAction(t)).filter(Boolean);
    actions.push({ stopwatch: 'reset' }, { pin: 'off' }, { monitor_input: { monitor: 2, input: 'usbc' } }, { app_volume: { app: ['spotify', 'vlc'], step: 'mute' } });
    actions.push({ lighting: 'profile' }, { sound: 'stop' }, { sound: { folder: 'Sounds', volume: 40 } }, { close: { app: 'spotify', force: true } });
    actions.push(...OBS_DO.map(([k]) => ({ obs: OBS_NEW[k] || k })), { obs: { source: 'Webcam', scene: 'Desk', show: true } });
    actions.push(...SL_DO.map(([k]) => ({ streamlabs: OBS_NEW[k] || k })), ...TWITCH_DO.map(([k]) => ({ twitch: TWITCH_NEW[k] || k })), { twitch: { marker: 'Boss fight' } },
      ...DISCORD_DO.map(([k]) => ({ discord: k === 'join' ? { join: '' } : k })), { discord: { join: '9', name: 'Lounge' } }, { discord: { soundboard: '' } }, { discord: { soundboard: '77', server: '5', name: 'Claude' } }, ...CLAUDE_DO.map(([k]) => ({ claude: k })));
    for (const action of actions) {
      commit(() => putKey(P(), 9, { key: 9, icon: 'play', action }));
      select({ t: 'none' });
      select({ t: 'key', i: 9 });
      await settle();
      await visit(`a key with ${JSON.stringify(action)}`);
    }
    commit(() => putKey(P(), 9, { key: 9, app_icon: 'Spotify', running: 'Spotify', hold: { close: 'Spotify' }, action: { run: 'spotify' } }));
    select({ t: 'none' });
    select({ t: 'key', i: 9 });
    await visit('a key for an app');
    for (const [name] of LIVE) {
      commit(() => putKey(P(), 9, { key: 9, show: name }));
      select({ t: 'none' });
      select({ t: 'key', i: 9 });
      await visit(`a key showing ${name}`);
    }
    for (const session of [2, 'MisterHUB']) {
      commit(() => putKey(P(), 9, { key: 9, show: 'claude', session, action: { claude: 'open' } }));
      select({ t: 'none' });
      select({ t: 'key', i: 9 });
      await visit(`a key for Claude Code session ${session}`);
    }
    for (const claude of [{ connected: true, off: true }, { connected: false }, { connected: null }, { connected: null, found: false }, { problem: '…' }]) {
      window.__claude = { file: 'C:\\settings.json', found: true, adds: '{}', ...claude };
      select({ t: 'none' });
      select({ t: 'connections' });
      await until(() => S.claude === window.__claude || S.claude?.connected === claude.connected, 'Claude Code');
      await visit(`connections with Claude Code ${JSON.stringify(claude)}`);
    }
    commit(() => putKey(P(), 9, { key: 9, label: '…', confirm: true, action: { volume: 1 }, looks: WHEN.filter(([w]) => w !== 'always').map(([w]) => ({ when: newWhen(w) })) }));
    select({ t: 'none' });
    select({ t: 'key', i: 9 });
    window.MH.input({ t: 'failed', key: 9, text: '…' });
    await visit('a key with every look');
    const rec = recordSteps(false);
    await visit('the macro recorder');
    S.macroRec.stop();
    await visit('nothing recorded');
    document.querySelector('.rec-row .btn').click();
    S.macroRec.key(new KeyboardEvent('keydown', { key: 'a', code: 'KeyA' }));
    S.macroRec.stop();
    await visit('a recording');
    dialog.close();
    await rec;
    const row = keysInARow(false);
    await visit('keys in a row');
    dialog.close();
    await row;
    for (const because of ['pinned', 'not_following', 'call', 'app', 'picked', 'home']) {
      window.MH.input({ t: 'why', why: { because, app: 'spotify' } });
      select({ t: 'none' });
      select({ t: 'profile' });
      await visit(`the profile, ${because}`);
    }
    for (const [k] of FADER_SETS) {
      commit(() => { P().faders = { 1: k ? { sets: { app_volume: { app_volume: ['spotify', 'vlc'] }, midi: { midi: { cc: 7 } }, obs: { obs: '' }, streamlabs: { streamlabs: '' }, light: { light: '' } }[k] || k } : {} }; });
      select({ t: 'none' });
      select({ t: 'fader', n: 1 });
      await visit(`a fader for ${k || 'nothing'}`);
    }
  };
}

/** What is the same in every language: names, keys, colours, addresses, files. */
const NAMES = /^(ctrl|ms|media|play|zoom|(ctrl|shift|alt|win)\+[\w+]+|#[0-9A-F]{6}|\w+:(\/\/|\\).*|[\w-]+\.exe|toggle|light\.\w+|\{.*\}|spotify|Mic\/Aux|.*\n.*|OBS Studio|OBS|Home Assistant|MIDI|MisterHUB|MasterHUB|MasterCTRL|Stream Deck|Tabler Icons|Discord|Spotify|Claude.*|GitHub|Windows|macOS|Linux|English|Español|Français|Deutsch|日本語|简体中文)$/;

const TESTS = {
  async 'linking a phone and removing it'(page) {
    await page.open();
    await page.run(async () => {
      const button = (text) => [...document.querySelectorAll('#panel button')].find((b) => b.textContent.toLowerCase() === text.toLowerCase() && !b.disabled);
      select({ t: 'screens' });
      await settle();
      same(!!button('Link a phone'), false, 'offered while phones are off');
      button('Show the hub on screen').click();
      await until(() => window.__calls.includes('onScreen'), 'the window being asked for');
      const phones = () => [...document.querySelectorAll('#panel [role=switch]')].find((b) => /phones/i.test(b.textContent));
      phones().click();
      await until(() => button('Link a phone'), 'the button');
      same(S.doc.on_screen.phones, true);
      button('Link a phone').click();
      await until(() => document.querySelector('.qr svg'), 'the QR code');
      same(document.querySelector('.invite .path').textContent.startsWith('http://192.168.1.20:4748/#'), true, 'the link');
      button('Cancel').click();
      await until(() => window.__calls.includes('phoneCancel') && button('Link a phone'), 'it being taken back');
      button('Link a phone').click();
      await until(() => document.querySelector('.qr svg'), 'another QR code');
      // A phone used it: the code goes and the phone is listed.
      window.__phones = [{ id: 'p1', name: 'iPhone', added: 1, seen: 1 }, { id: 'p2', name: 'My tablet', added: 2, seen: 2 }];
      await until(() => !document.querySelector('.qr'), 'the code going away', 5000);
      same(document.querySelector('#panel').textContent.includes('My tablet'), true, 'the new phone');
      document.querySelector('[aria-label="Remove iPhone"]').click();
      await until(() => window.__removed === 'p1', 'the phone being removed');
      phones().click();
      await settle();
      same(S.doc.on_screen, undefined, 'left in the config');
    });
  },

  async 'signing in to Twitch and Discord, and choosing what is there'(page) {
    await page.open();
    await page.run(async () => {
      const button = (text) => [...document.querySelectorAll('#panel button')].find((b) => b.textContent.toLowerCase() === text.toLowerCase() && !b.disabled);
      select({ t: 'connections' });
      commit((d) => { d.twitch = { client_id: '' }; }, { panel: true });
      await until(() => S.who?.twitch === null, 'who is signed in');
      renderPanel();
      if (button('Sign in')) throw new Error('signs in without a client ID');
      commit((d) => { d.twitch.client_id = 'abc'; }, { panel: true });
      await until(() => button('Sign in'), 'the button');
      window.__wait = true;
      button('Sign in').click();
      await until(() => document.querySelector('.sign-code')?.textContent === 'ABCD-1', 'the code');
      window.__wait = false;
      await until(() => document.querySelector('#panel').textContent.includes('Signed in as sam'), 'the name');
      button('Sign out').click();
      await until(() => button('Sign in'), 'signing out');
      commit((d) => { delete d.twitch; d.discord = { client_id: '123' }; }, { panel: true });
      await until(() => button('Sign in'), 'the Discord button');
      button('Sign in').click();
      await until(() => document.querySelector('#panel').textContent.includes('Signed in as kim'), 'the name on Discord');
      commit(() => putKey(P(), 9, { key: 9, action: { discord: { join: '' } } }));
      select({ t: 'key', i: 9 });
      const list = () => document.querySelector('#panel select[aria-label="Voice channel"]');
      await until(() => list()?.options.length === 3, 'the channels');
      list().value = '7';
      list().dispatchEvent(new Event('change'));
      const got = JSON.stringify(keyOf(P(), 9).action);
      if (got !== '{"discord":{"join":"7","name":"Lounge"}}') throw new Error(got);
    });
  },
  async 'adding and updating plugins from the catalog'(page) {
    await page.open();
    await page.run(async () => {
      const button = (text, root = '#panel') => [...document.querySelectorAll(`${root} button`)].find((b) => b.textContent.trim().toLowerCase() === text.toLowerCase());
      select({ t: 'plugins' });
      await until(() => button('Update…'), 'the update');
      button('Browse plugins…').click();
      await until(() => document.querySelectorAll('#modal .gallery-card').length === 2, 'the plugins');
      const search = document.querySelector('#modal input[type=search]');
      search.value = 'lights';
      search.dispatchEvent(new Event('input'));
      same([...document.querySelectorAll('#modal .gallery-card strong')].map((x) => x.textContent), ['Lights at Home']);
      document.querySelector('#modal .gallery-card').click();
      await until(() => button('Add', '#modal'), 'the question');
      const says = document.querySelector('#modal').textContent;
      for (const s of ['is a program', 'github.com/a/0', 'ab'.repeat(32), 'Node.js', '1.5 MB']) same(says.includes(s), true, s);
      button('Cancel', '#modal').click();
      await settle();
      same(window.__added ?? null, null, 'added without a yes');
      same([...document.querySelectorAll('#modal .gallery-card strong')].map((x) => x.textContent), ['Lights at Home'], 'back in the list, as it was');
      button('Close', '#modal').click();
      await settle();
      window.__refuse = 'it isn’t the file';
      button('Update…').click();
      await until(() => button('Update', '#modal'), 'the question');
      same(document.querySelector('#modal').textContent.includes('1.9 → 1.10'), true, 'the versions');
      button('Update', '#modal').click();
      await until(() => document.querySelector('#modal').textContent.includes('it isn’t the file'), 'why not');
      same(window.__added, { uuid: 'com.discord', sha256: 'ab'.repeat(32) });
      window.__refuse = null;
      window.__catalog = [];
      button('Try again', '#modal').click();
      await until(() => document.querySelector('#modal').hidden && !button('Update…'), 'it being up to date');
    });
  },

  async 'connecting Claude Code, and keys for its sessions'(page) {
    await page.open();
    await page.run(async () => {
      const button = (text, root = '#panel') => [...document.querySelectorAll(`${root} button`)].find((b) => b.textContent.trim().toLowerCase() === text.toLowerCase());
      const inList = (name) => libraryGroups().flatMap(([, l]) => l).some((a) => a.name === name);
      select({ t: 'connections' });
      await until(() => button('Connect…'), 'the button');
      same(inList('A Claude Code session'), false, 'listed before it can work');
      button('Connect…').click();
      await until(() => document.querySelector('.claude-adds'), 'what is added being shown');
      same(document.querySelector('#modal .path').textContent.includes('.claude'), true, 'the file');
      button('Cancel', '#modal').click();
      await settle();
      same([window.__calls.includes('claudeConnect'), S.doc.claude ?? null], [false, null], 'connected without a yes');
      button('Connect…').click();
      await until(() => button('Connect', '#modal'), 'the question');
      button('Connect', '#modal').click();
      await until(() => button('Disconnect'), 'being connected');
      same(S.doc.claude, { enabled: true });
      same([inList('A Claude Code session'), inList('Allow what Claude asks')], [true, false], 'the list');
      [...document.querySelectorAll('#panel [role=switch]')].find((b) => /Answer Claude/.test(b.textContent)).click();
      await settle();
      same(S.doc.claude, { enabled: true, answer: true });
      const item = (name) => libraryGroups().flatMap(([, l]) => l).find((a) => a.name === name);
      applyAction(item('A Claude Code session'), { t: 'key', i: 9 });
      same(keyOf(P(), 9), { key: 9, show: 'claude', action: { claude: 'open' } });
      select({ t: 'key', i: 9 });
      button('By number').click();
      await settle();
      same(keyOf(P(), 9).session, 1);
      same(keyAsk(keyOf(P(), 9), {}, { css: 72 })[0].live.caption, 'Claude 1');
      button('Show a title instead').click();
      await settle();
      same(keyOf(P(), 9), { key: 9, action: { claude: 'open' }, session: 1 });
      // Allowing asks by itself, and isn't offered where nobody would see what's asked.
      applyAction(item('Allow what Claude asks'), { t: 'key', i: 9 });
      select({ t: 'key', i: 9 });
      same(document.querySelector('#panel').textContent.includes('Ask before it does it'), false, 'asks twice');
      const ways = () => [...document.querySelectorAll('#panel select[aria-label="What to do with a Claude Code session"]')].map((x) => x.options.length);
      same(ways(), [3]);
      commit(() => putKey(P(), 9, { key: 9, hold: { claude: 'open' } }), { panel: true });
      same(ways(), [2]);
      select({ t: 'connections' });
      await until(() => button('Disconnect'), 'the button');
      button('Disconnect').click();
      await until(() => button('Connect…'), 'being disconnected');
      same(S.doc.claude ?? null, null);
    });
  },

  async 'every action in the list goes on a key and has an editor'(page) {
    await page.open();
    const n = await page.run(async () => {
      commit((d) => { d.obs = {}; d.streamlabs = {}; d.twitch = { client_id: 'abc' }; d.discord = { client_id: '123' }; });
      loadObsLists(true);
      loadApps();
      await until(() => S.apps?.length && S.obsLists, 'the lists');
      const items = [...libraryGroups().flatMap(([, list]) => list), ...appItems()].filter((a) => fits(a, 'key'));
      for (const a of items) {
        commit(() => putKey(P(), 9, null) ?? null);
        select({ t: 'none' });
        applyAction(a, { t: 'key', i: 9 });
        const k = keyOf(P(), 9);
        if (!k || !(k.action || k.show || k.plugin)) throw new Error(`“${a.name}” put nothing on the key: ${JSON.stringify(k)}`);
        select({ t: 'key', i: 9 });
        if (k.action && !describeAction(k.action)) throw new Error(`“${a.name}” isn't described`);
      }
      return items.length;
    });
    if (n < 70) throw new Error(`only ${n} actions in the list`);
  },

  async 'an app’s key shows that it’s open and closes it when held'(page) {
    await page.open();
    await page.run(async () => {
      loadApps();
      await until(() => S.apps?.length, 'the apps');
      applyAction(appItems().find((a) => a.name === 'Visual Studio Code'), { t: 'key', i: 9 });
      const k = keyOf(P(), 9);
      same([k.running, k.hold], ['Visual Studio Code', { close: 'Visual Studio Code' }], 'the key');
      select({ t: 'key', i: 9 });
      const on = () => [...document.querySelectorAll('#panel [role=switch][aria-checked=true]')];
      same(on().length, 3, 'the switches: its dot, bringing it forward, closing it');
      on()[0].click();
      on()[0].click();
      same([keyOf(P(), 9).running, keyOf(P(), 9).hold], [undefined, undefined], 'both off');
    });
  },

  async 'what’s on a module is in the middle of it, clear of its button'(page) {
    for (const how of ['', 'turn=vertical', 'faders', 'mods=base']) {
      await page.open(how);
      await page.run(async () => {
        setShowAway(true);
        select({ t: 'none' });
        await settle();
        const cards = [...document.querySelectorAll('.board > .card:not(.plate)')];
        if (cards.length < 3) throw new Error('modules are missing');
        for (const card of cards) {
          const name = card.getAttribute('aria-label');
          const away = card.classList.contains('away');
          same(card.title, away ? name : '', 'the tooltip');
          same(/not connected$/.test(name), away, `what ${name} says`);
          const m = card.getBoundingClientRect();
          const on = [...card.querySelectorAll('.key, .dial-ring, .knob, .wheel, .track')].map((el) => el.getBoundingClientRect());
          const middle = (from, to) => (Math.min(...on.map((r) => r[from])) + Math.max(...on.map((r) => r[to]))) / 2;
          const off = [middle('left', 'right') - (m.left + m.right) / 2, middle('top', 'bottom') - (m.top + m.bottom) / 2];
          if (off.some((n) => Math.abs(n) > 1)) throw new Error(`${name} is off by ${off}`);
          // Nothing of the module's is under the bottom of its button.
          for (const r of [card.querySelector('.foot-btn')].filter(Boolean).map((x) => x.getBoundingClientRect())) {
            for (let x = r.left + 1; x < r.right; x += 4) {
              const under = document.elementsFromPoint(x, r.bottom - 2).find((el) => el.matches('.key, .dial-ring, .knob, .wheel, .track'));
              if (under) throw new Error(`${name}: ${under.className} is under its button`);
            }
          }
        }
      });
    }
  },

  async 'a sound is picked, and turned into a random one'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => putKey(P(), 9, { key: 9, action: { sound: '' } }));
      select({ t: 'key', i: 9 });
      const button = (text) => [...document.querySelectorAll('#panel button')].find((b) => b.textContent.trim() === text);
      button('Browse…').click();
      await until(() => keyOf(P(), 9).action.sound, 'the file');
      same(keyOf(P(), 9).action, { sound: 'C:\\Sounds\\ding dong.mp3' }, 'the file');
      button('Random').click();
      button('Browse…').click();
      await until(() => keyOf(P(), 9).action.sound.folder, 'the folder');
      same(keyOf(P(), 9).action, { sound: { folder: 'C:\\Sounds' } }, 'the folder');
      button('Stop Sounds').click();
      same(keyOf(P(), 9).action, { sound: 'stop' }, 'stop');
    });
  },

  async 'a sound loops, fades and plays elsewhere, and Settings says where all of them go'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => putKey(P(), 9, { key: 9, action: { sound: 'a.mp3' } }));
      select({ t: 'key', i: 9 });
      const now = () => keyOf(P(), 9).action;
      const pick = (label, v) => { const el = document.querySelector(`#panel select[aria-label="${label}"]`); el.value = v; el.dispatchEvent(new Event('change', { bubbles: true })); };
      const flip = (text) => [...document.querySelectorAll('#panel .switch')].find((b) => b.textContent.trim().startsWith(text)).click();
      await until(() => [...document.querySelectorAll('#panel select[aria-label="Plays on"] option')].length === 4, 'the devices');
      flip('Loop');
      pick('Fade out', '2');
      same(now(), { sound: { file: 'a.mp3', loop: true, fade_out: 2 } }, 'loop and fade');
      pick('Plays on', 'CABLE Input (VB-Audio)');
      flip('On Windows’ own device too');
      same(now().sound.output, ['default', 'CABLE Input (VB-Audio)'], 'both devices');
      flip('Loop');
      pick('Fade out', '0');
      pick('Plays on', '');
      same(now(), { sound: 'a.mp3' }, 'all of it off again');

      select({ t: 'general' });
      pick('Sounds play on', 'CABLE Input (VB-Audio)');
      same(S.doc.sounds, { output: 'CABLE Input (VB-Audio)' }, 'where all sounds play');
      const keys = document.querySelector('#panel input[aria-label="Keys to hold while a sound plays"]');
      keys.value = 'f13'; keys.dispatchEvent(new Event('input', { bubbles: true }));
      same(S.doc.sounds.push_to_talk, 'f13', 'the keys to hold');
      keys.value = ''; keys.dispatchEvent(new Event('input', { bubbles: true }));
      pick('Sounds play on', 'default');
      same(S.doc.sounds, undefined, 'nothing set');
    });
  },

  async 'Discord’s soundboard is offered only when Discord tells its sounds'(page) {
    await page.open();
    await page.run(async () => {
      commit((d) => { d.discord = { client_id: '123' }; });
      commit(() => putKey(P(), 9, { key: 9, action: { discord: 'mute' } }));
      window.__noSounds = true;
      select({ t: 'key', i: 9 });
      const what = () => document.querySelector('#panel select[aria-label="What Discord does"]');
      const offered = () => [...what().options].some((o) => o.value === 'soundboard');
      await new Promise((r) => { setTimeout(r, 100); });
      same(offered(), false, 'one that doesn’t tell');
      window.__noSounds = false;
      loadDiscordSounds(true);
      await until(offered, 'the choice');
      const pick = (el, v) => { el.value = v; el.dispatchEvent(new Event('change', { bubbles: true })); };
      pick(what(), 'soundboard');
      pick(document.querySelector('#panel select[aria-label="Sound"]'), '77');
      same(keyOf(P(), 9).action, { discord: { soundboard: '77', server: '5', name: 'Claude' } }, 'a server’s sound');
      pick(document.querySelector('#panel select[aria-label="Sound"]'), '1');
      same(keyOf(P(), 9).action, { discord: { soundboard: '1', name: 'Spotify' } }, 'one of Discord’s own');
    });
  },

  async 'Check for updates is on About alone, and says what it found'(page) {
    await page.open();
    await page.run(async () => {
      const button = (text) => [...document.querySelectorAll('#panel button')].find((b) => b.textContent === text);
      const said = () => document.querySelector('#panel [role="status"]').textContent;
      select({ t: 'general' });
      same(!!button('Check for Updates'), false, 'not on General');
      select({ t: 'about' });
      const daily = () => [...document.querySelectorAll('#panel [role="switch"]')].find((x) => /once a day/i.test(x.textContent));
      daily().click();
      same(S.doc.update_check, false, 'the daily check goes off there');
      daily().click();
      same('update_check' in S.doc, false, 'and on');
      same(said(), '', 'nothing before it’s asked');
      button('Check for Updates').click();
      await until(() => said().includes('is the newest version'), 'the newest version');
      window.__offline = true;
      button('Check for Updates').click();
      await until(() => said().includes('GitHub answered 503'), 'what went wrong');
      window.__offline = false;
      window.__newer = { version: '99.0.0' };
      button('Check for Updates').click();
      await until(() => said().includes('MisterHUB 99.0.0 is out'), 'the new one');
      same([!!button('Update Now'), !!button('What’s New'), !!button('Check for Updates')], [true, true, true], 'the buttons');
      // Asked on one page and answered on another: that one stays as it is.
      const asked = checkUpdate();
      select({ t: 'profile' });
      const panel = document.querySelector('#panel').firstElementChild;
      await asked;
      same(document.querySelector('#panel').firstElementChild === panel, true, 'another page isn’t drawn again');
    });
  },

  async 'after an update the window is back where it was'(page) {
    const at = (o) => page.open(`at=${encodeURIComponent(JSON.stringify(o))}`);
    const shown = () => page.run(() => ({ profile: P().name, page: curPage(), sel: S.sel, side: S.side }));
    // Where it is gets said, once it stays there; and at the latest when the update starts.
    await page.open('update');
    const said = await page.run(async () => {
      const last = () => window.__at?.at(-1);
      await until(last, 'where it opened');
      S.p = 1;
      setCurPage(1);
      renderAll();
      select({ t: 'knob', pos: 'left' });
      await until(() => last().sel.t === 'knob', 'the knob');
      const knob = last();
      const n = window.__at.length;
      renderAll();
      await new Promise((r) => { setTimeout(r, 400); });
      same(window.__at.length, n, 'the same place isn’t said again');
      select({ t: 'about' });
      await installUpdate();
      const calls = window.__calls;
      same(calls.lastIndexOf('at') > 0 && calls.lastIndexOf('at') < calls.indexOf('updateInstall'), true, 'said before the update starts');
      same(last().sel, { t: 'about' }, 'and it’s the page that was open');
      return { knob, about: last() };
    });
    for (const o of [said.knob, said.about, { ...said.knob, side: 'list' }, { ...said.knob, sel: { t: 'none' }, side: 'list' }]) {
      await at(o);
      const now = await shown();
      if (JSON.stringify(now) !== JSON.stringify(o)) throw new Error(`back at ${JSON.stringify(now)}, not ${JSON.stringify(o)}`);
    }
    // What's gone by then, or makes no sense, is left out.
    await at({ profile: 'gone', page: 7, sel: { t: 'knob', pos: 'top' }, side: 'edit' });
    const none = JSON.stringify(await shown());
    if (none !== JSON.stringify({ profile: 'media', page: 0, sel: { t: 'none' }, side: 'list' })) throw new Error(`opened at ${none}`);
  },

  async 'the gallery shows logos, asked for once and only where there is one'(page) {
    await page.open();
    await page.run(async () => {
      const open = async () => {
        browseGallery('app');
        await until(() => document.querySelectorAll('#modal .gallery-card').length === 2, 'the cards');
      };
      const icons = () => [...document.querySelectorAll('#modal .gallery-card .gallery-icon')].map((x) => x.tagName);
      await open();
      await until(() => icons()[0] === 'IMG', 'the logo');
      same(icons(), ['IMG', 'SPAN'], 'a letter for the one without');
      document.querySelector('#modal .modal-foot button, #modal .buttons button, #modal button.btn').click();
      await until(() => document.querySelector('#modal').hidden, 'closed');
      await open();
      same(icons(), ['IMG', 'SPAN'], 'there at once the second time');
      same(window.__logos, ['a'], 'asked for once');
    });
  },

  async 'a soundboard is made from sounds that are picked, dropped or in a folder'(page) {
    await page.open();
    await page.run(async () => {
      const { modal, press, dropped } = window.__maker = {
        modal: () => document.querySelector('#modal'),
        press: (text) => [...document.querySelectorAll('#modal button')].find((b) => b.textContent === text || b.getAttribute('aria-label') === text).click(),
        dropped: (el, files) => {
          const dt = new DataTransfer();
          for (const [name, text] of files) dt.items.add(new File([text], name));
          for (const t of ['dragover', 'drop']) el.dispatchEvent(new DragEvent(t, { dataTransfer: dt, bubbles: true, cancelable: true }));
        },
      };
      const names = () => [...document.querySelectorAll('.maker-row input')].map((x) => x.value);
      same(['03_air-horn.mp3', 'C:\\x\\2 b.wav', '808.wav', 'DJ_set.ogg'].map(soundName), ['Air horn', 'B', '808', 'DJ set'], 'names');
      let going = soundboardMaker();
      await until(() => !modal().hidden, 'the window');
      const make = () => document.querySelector('#modal .btn.primary');
      same(!!(make().disabled), true, 'nothing to make yet');
      press('Add Sounds…');
      await until(() => names().length === 2, 'the picked ones');
      same(names(), ['Air horn', 'Drum roll'], 'their names');
      dropped(document.querySelector('.maker'), [['ding.wav', 'abc'], ['old.wav', 'x'], ['readme.txt', 'no']]);
      await until(() => names().length === 4 && !make().disabled, 'the dropped ones');
      same(window.__kept, [['ding.wav', 'abc'], ['old.wav', 'x']], 'only sounds are kept, whole');
      same(!!(document.querySelector('.maker-said').textContent.includes('readme.txt')), true, 'and what wasn’t is told');
      window.__long = true;
      press('Listen to “Ding”');
      await until(() => window.__hears === 'sounds\\mine\\ding.wav', 'it plays');
      same(document.querySelectorAll('.maker-row .on').length, 1, 'and shows');
      window.__long = false; window.__wrong = 'Windows can’t play that';
      await until(() => !document.querySelector('.maker-row .on'), 'its end');
      same(document.querySelector('.maker-said').textContent, 'Windows can’t play that', 'why it didn’t');
      window.__wrong = null;
      press('Move “Ding” up');
      same(names(), ['Air horn', 'Ding', 'Drum roll', 'Old'], 'moved');
      press('Remove “Old”');
      const first = document.querySelector('.maker-row input');
      first.value = 'Horn'; first.dispatchEvent(new Event('input'));
      // Icons: a picture dropped on a sound, one from the list for another, a logo for the board.
      dropped(document.querySelectorAll('.maker-row')[2], [['drum.png', 'x']]);
      await until(() => document.querySelector('.maker-row .icon-own'), 'its own picture');
      press('Icon of “Ding”');
      await until(() => document.querySelector('.icon-choice'), 'the icons');
      document.querySelector('.icon-choice[title="mic"]').click();
      await until(() => names().length === 3, 'back, with everything as it was');
      press('The soundboard’s icon');
      await until(() => document.querySelector('.icon-choice'), 'the icons again');
      press('My Own Picture…');
      await until(() => document.querySelector('.maker-icon .icon-own'), 'the logo');
      const n = S.doc.profiles.length;
      make().click();
      await going;
      const p = P();
      same([p.name, p.base], ['My sounds', 'Base'], 'the profile');
      same(p.keys.map((k) => [k.key, k.label]), [[0, 'Horn'], [1, 'Ding'], [2, 'Drum roll'], [9, 'Stop']], 'its keys');
      same([p.icon, ...p.keys.map((k) => k.icon)], ['picture:C:\\Pictures\\logo.png', 'music', 'mic', 'picture:pictures\\mine\\drum.png', 'stop'], 'the icons');
      same(p.keys[2].action, { sound: 'C:\\Sounds\\drum roll.wav' }, 'a key');
      same(!!(S.doc.profiles.length > n), true, 'added');
      same(window.__forgot, undefined, 'nothing it uses is removed');

      // A folder names it, and a big one takes pages.
      window.__sounds = { name: 'Party', files: Array.from({ length: 100 }, (_, i) => `s${i}.wav`) };
      going = soundboardMaker();
      await until(() => !modal().hidden, 'the window again');
      press('Add a Folder…');
      await until(() => names().length === 100, 'the folder');
      same(!!(document.querySelector('.maker-said').textContent.includes('80')), true, 'how many fit');
      make().click();
      await going;
      same([P().name, P().pages.length, P().pages[0].keys.length], ['Party', 10, 10], 'a big one');
      same(P().pages[1].keys[0].action.sound, 's8.wav', 'goes on where the page before ended');

      // Given up on: what was kept for it goes again, but not what was there before.
      const had = S.doc.profiles.length;
      going = soundboardMaker();
      await until(() => !modal().hidden, 'the window once more');
      dropped(document.querySelector('.maker'), [['gone.wav', 'x'], ['old.wav', 'x']]);
      await until(() => names().length === 2, 'both');
      press('Cancel');
      await going;
      await until(() => window.__forgot, 'the tidying');
      same([S.doc.profiles.length, window.__forgot, window.__hears], [had, ['sounds\\mine\\gone.wav'], null], 'nothing left behind');
    });
  },

  async 'sounds dropped on the hub go on its keys'(page) {
    await page.open();
    await page.run(async () => {
      const drop = (el, files) => {
        const dt = new DataTransfer();
        for (const name of files) dt.items.add(new File(['x'], name));
        el.dispatchEvent(new DragEvent('dragover', { dataTransfer: dt, bubbles: true, cancelable: true }));
        const marked = document.querySelectorAll('#stage .drop').length;
        el.dispatchEvent(new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }));
        return marked;
      };
      const taken = Array.from({ length: 15 }, (_, i) => i).filter((i) => keyHas(keyOf(P(), i)));
      const at = taken[0];
      const next = Array.from({ length: 15 }, (_, n) => (at + n) % 15).find((i) => !taken.includes(i));
      same(drop(document.querySelector(`#stage [data-key="${at}"]`), ['one.wav', 'two.mp3']), 1, 'the key shows it');
      await until(() => keyOf(P(), next)?.action?.sound, 'the keys');
      same([keyOf(P(), at).action.sound, keyOf(P(), next).action.sound, keyOf(P(), at).label], ['sounds\\mine\\one.wav', 'sounds\\mine\\two.mp3', 'One'], 'on it and the next empty one');
      same([S.sel.t, S.sel.i], ['key', at], 'picked, to change it');
      // A picture is the icon of the key it's dropped on, which does what it did.
      drop(document.querySelector(`#stage [data-key="${at}"]`), ['logo.png']);
      await until(() => keyOf(P(), at).icon === 'picture:pictures\\mine\\logo.png', 'the icon');
      same(keyOf(P(), at).action.sound, 'sounds\\mine\\one.wav', 'its sound stays');
      // Full: nothing is replaced unless it's dropped on.
      commit(() => { for (let i = 0; i < 15; i++) if (!keyHas(keyOf(P(), i))) putKey(P(), i, { key: i, label: 'x' }); });
      drop(document.querySelector('#stage'), ['three.wav']);
      await until(() => window.__forgot?.length, 'no room');
      same(window.__forgot, ['sounds\\mine\\three.wav'], 'not kept');
      const e = new DragEvent('drop', { dataTransfer: (() => { const d = new DataTransfer(); d.items.add(new File(['x'], 'a.wav')); return d; })(), bubbles: true, cancelable: true });
      document.querySelector('#panel').dispatchEvent(e);
      same(!!(e.defaultPrevented), true, 'anywhere else, the file isn’t opened');
    });
  },

  async 'changes save themselves, undo, and wait when they can’t be saved'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => putKey(P(), 9, { key: 9, label: 'One' }));
      await until(() => window.__config?.profiles[0].keys.some((k) => k.label === 'One'), 'the save');
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', ctrlKey: true, bubbles: true }));
      await until(() => !window.__config.profiles[0].keys.some((k) => k.label === 'One'), 'undo, saved too');
      window.__fail = true;
      commit(() => putKey(P(), 9, { key: 9, label: 'Two' }));
      await until(() => !document.querySelector('#save').hidden, 'the Save button');
      window.__fail = false;
      document.querySelector('#save').click();
      await until(() => window.__config.profiles[0].keys.some((k) => k.label === 'Two'), 'the save by hand');
    });
  },

  async 'a switch with nothing beside it is saved too'(page) {
    await page.open();
    await page.run(async () => {
      commit((d) => { d.obs = {}; });
      await until(() => window.__config?.obs, 'OBS on');
      commit((d) => { d.streamlabs = {}; d.screensaver = {}; });
      await until(() => window.__config.streamlabs && window.__config.screensaver, 'the others on');
      commit((d) => { delete d.obs; });
      await until(() => !window.__config.obs, 'OBS off');
    });
  },

  async 'a page turned on the hub leaves what’s being typed alone'(page) {
    await page.open();
    await page.run(async () => {
      const key = (label) => [{ key: 3, label, action: { keys: 'f1' } }];
      S.p = 1;
      P().pages = [{ name: 'One', keys: key('First') }, { name: 'Two', keys: key('Second') }];
      setCurPage(0);
      renderAll();
      select({ t: 'key', i: 3 });
      window.MH.input({ t: 'profile', name: P().name });
      await settle();
      const box = [...document.querySelectorAll('#panel textarea, #panel input')].find((x) => x.value === 'First');
      box.focus();
      window.MH.input({ t: 'page', page: 1 });
      box.value = 'First!';
      box.dispatchEvent(new Event('input', { bubbles: true }));
      box.dispatchEvent(new Event('change', { bubbles: true }));
      same(P().pages.map((g) => g.keys[0].label), ['First!', 'Second'], 'the labels');
    });
  },

  async 'a file that can’t be shown is never written over, and the window closes'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => putKey(P(), 9, { key: 9, label: 'One' }));
      await until(() => window.__saved > 0, 'a save');
      window.__broken = 'expected a value at line 3';
      await load();
      const saves = window.__saved;
      undo();
      await new Promise((r) => setTimeout(r, 1200));
      same([S.doc, window.__saved], [null, saves], 'nothing to undo there');
      window.__calls.length = 0;
      MH.requestClose();
      await until(() => window.__calls.includes('close'), 'closing');
    });
    await page.open();
    await page.run(async () => {
      // A table where a list goes: it can't even be made into what's saved.
      S.doc.profiles[0].keys = { key: 1, label: 'x' };
      window.__calls.length = 0;
      MH.requestClose();
      await until(() => window.__calls.includes('close') || document.querySelector('#modal .modal'), 'closing, or the question');
      if (!window.__calls.includes('close')) [...document.querySelectorAll('#modal button')].find((b) => /without/i.test(b.textContent)).click();
      await until(() => window.__calls.includes('close'), 'closing');
    });
  },

  async 'a profile takes no more pages than the hub does'(page) {
    await page.open();
    await page.run(async () => {
      S.p = 0;
      for (let i = 0; i < MAX_PAGES + 2; i++) await addPage();
      same([pageCount(P()), problems().length], [MAX_PAGES, 0], 'pages, and problems');
    });
  },

  async 'every idea goes on in one click, and comes off again'(page) {
    await page.open();
    await page.run(async () => {
      const before = JSON.stringify(finalDoc());
      const all = IDEAS.flatMap(([, list]) => list);
      same(all.length > 10, true, 'plenty of ideas');
      // Their icons are ones every PC has.
      const common = window.__common.map((i) => i.name);
      const icons = all.flatMap((i) => [i, ...ideaItems(i.keys), ...ideaItems(i.dial)]).map((x) => x.icon).filter(Boolean);
      same(icons.filter((i) => !common.includes(i)), [], 'icons to download');
      for (const idea of all) {
        if (Array.isArray(idea.keys || idea.dial)) same(ideaItems(idea.keys || idea.dial).length, (idea.keys || idea.dial).length, `every action of “${idea.name}” is known`);
        browseIdeas();
        await until(() => document.querySelector('.ideas'), 'the ideas');
        [...document.querySelectorAll('.ideas .gallery-card')].find((c) => c.querySelector('strong').textContent.toLowerCase() === idea.name.toLowerCase()).click();
        await until(() => document.querySelector('#modal').hidden && JSON.stringify(finalDoc()) !== before, idea.name);
        if (idea.dial) same(P().dial.menu.length, ideaItems(idea.dial).length, idea.name);
        else {
          const has = view(P()).keys.filter(keyHas).length;
          same(has >= idea.keys.length, true, `${idea.name}: ${has} keys`);
          // None of the keys that were there made way.
          same(ownKey(S.doc.profiles[0], 0, 0).label, 'Play\nPause', idea.name);
        }
        undo();
        same(JSON.stringify(finalDoc()), before, `after undoing ${idea.name}`);
      }
    });
  },

  async 'an idea that doesn’t fit gets a page, with keys there and back'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => { for (let i = 0; i < 13; i++) putKey(P(), i, { key: i, label: 'x', action: { keys: 'a' } }); });
      const music = IDEAS[0][1][0];
      addIdea(music);
      same([P().pages.length, curPage()], [2, 1], 'the page');
      same(ownKey(P(), 13, 0).action, { page: 'next' }, 'the key there');
      same(ownKey(P(), 14, 1).action, { page: 'previous' }, 'the key back');
      same(P().pages[1].keys.length, music.keys.length + 1, 'its keys');
      addIdea(music, true);
      same([P().name, P().keys.length], ['Music', music.keys.length], 'as a profile');
    });
  },

  async 'the dial’s menu is made, filled and left again'(page) {
    await page.open();
    await page.run(async () => {
      select({ t: 'dial' });
      const button = (text) => [...document.querySelectorAll('#panel button')].find((b) => b.textContent.trim().toLowerCase() === text);
      button('a menu').click();
      same(P().dial.menu.length, 3, 'its first lines');
      same(document.querySelectorAll('.dial-menu i').length, 3, 'on the picture of the dial');
      const find = (name) => libraryGroups().flatMap(([, l]) => l).find((a) => a.name === name);
      applyAction(find('Lock the PC'), { t: 'dial' });
      same(P().dial.menu[3].label, 'Lock', 'an action from the list is a line');
      const up = document.querySelector('#panel [aria-label="Move line 4 up"]');
      up.click();
      same(P().dial.menu[2].label, 'Lock', 'moved up');
      const input = document.querySelector('#panel .menu-line input');
      input.value = 'Go';
      input.dispatchEvent(new Event('input'));
      await until(() => window.__config?.profiles[0].dial.menu?.[0].label === 'Go', 'the save');
      button('a turn and a press').click();
      same([finalDoc().profiles[0].dial.menu, P().dial.turn], [undefined, { volume: 2 }], 'back as it was');
      // One built on it that leaves the menu says so, or the base's would come back.
      commit((d) => { d.profiles[0].dial.menu = newMenu(); S.p = 2; });
      same(partOf(P(), 'dial').menu.length, 3, 'from its base');
      commit(() => { P().dial = { menu: [] }; });
      same([partOf(P(), 'dial').menu, finalDoc().profiles[2].dial], [[], { menu: [] }], 'without it');
    });
  },

  async 'a macro’s step holds keys for the next ones'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => putKey(P(), 9, { key: 9, action: { macro: [{ keys: '' }, { game_keys: 'w' }, { wait: 200 }] } }));
      select({ t: 'key', i: 9 });
      const steps = () => keyOf(P(), 9).action.macro;
      const step = (j) => document.querySelectorAll('#panel .step-row')[j];
      const pick = (j, t) => {
        const s = step(j).querySelector('select');
        s.value = t;
        s.dispatchEvent(new Event('change'));
      };
      pick(0, 'hold_keys');
      const input = step(0).querySelector('input');
      same([input.placeholder, input.getAttribute('aria-label')], ['ctrl', 'Keys to hold'], 'its box');
      input.value = 'ctrl';
      input.dispatchEvent(new Event('input'));
      same(step(0).textContent.includes('while the next steps run'), true, 'says how long');
      pick(2, 'let_go');
      same(step(2).querySelector('select').value, 'let_go', 'still chosen');
      const want = [{ hold_keys: 'ctrl' }, { game_keys: 'w' }, { let_go: 'all' }];
      same(steps(), want, 'the steps');
      same(steps().map(describeAction), ['Hold ctrl', 'Game: w', 'Let go of the keys'], 'in words');
      await until(() => JSON.stringify(window.__config?.profiles[0].keys.find((k) => k.key === 9)?.action?.macro) === JSON.stringify(want), 'the save');
      // Only a macro has something to let go of.
      select({ t: 'key', i: 10 });
      same([...document.querySelectorAll('#panel option')].some((o) => o.value === 'let_go'), false, 'not on a key');
    });
  },

  async 'recordings become the steps MisterHUB’s import makes'(page) {
    const cases = JSON.parse(fs.readFileSync(path.join(__dirname, 'recorded.json'), 'utf8'));
    await page.open();
    await page.run(`() => {
      for (const c of ${JSON.stringify(cases)}) same(stepsFrom(c.events, c), c.steps, c.what);
    }`);
  },

  async 'a macro is recorded'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => putKey(P(), 9, { key: 9, action: { macro: [{ keys: '' }] } }));
      select({ t: 'key', i: 9 });
      const steps = () => keyOf(P(), 9)?.action.macro;
      const button = (text, inside = '#panel') => [...document.querySelectorAll(`${inside} button`)].find((b) => b.textContent.toLowerCase() === text.toLowerCase());
      const press = (type, key, code, more = {}) => {
        const e = new KeyboardEvent(type, { key, code, bubbles: true, cancelable: true, ...more });
        document.activeElement.dispatchEvent(e);
        same(e.defaultPrevented, true, `${key} goes nowhere else`);
      };
      button('Record…').click();
      await until(() => S.macroRec, 'the recorder');
      // Enter came up from the press that opened it, which is no part of the recording.
      press('keyup', 'Enter', 'Enter');
      press('keydown', 'Control', 'ControlLeft');
      for (const [k, code] of [['w', 'KeyW'], ['s', 'KeyS'], ['1', 'Numpad1']]) {
        press('keydown', k, code, { ctrlKey: true });
        press('keydown', k, code, { ctrlKey: true, repeat: true });
        press('keyup', k, code, { ctrlKey: true });
      }
      press('keyup', 'Control', 'ControlLeft');
      same([...document.querySelectorAll('.steps-shown li:not(.wait)')].map((x) => x.textContent), ['Hold ctrl', 'w', 's', 'num1'], 'shown as it goes');
      press('keydown', 'Escape', 'Escape');
      same([S.macroRec, document.activeElement.textContent.toLowerCase(), $('#modal').hidden], [null, 'record again', false], 'Esc only stops');
      button('Keep my pauses', '#modal').click();
      button('For a game', '#modal').click();
      button('Add the steps', '#modal').click();
      const want = [{ hold_keys: 'ctrl' }, { game_keys: 'w' }, { game_keys: 's' }, { game_keys: 'num1' }];
      await until(() => steps().length > 1, 'the steps');
      same(steps(), want, 'in place of the empty one');
      // Given up on, it adds nothing and hears nothing more.
      button('Record…').click();
      await until(() => S.macroRec, 'the recorder again');
      // Held since before it began, and let go where it wasn't heard.
      press('keydown', 'a', 'KeyA', { shiftKey: true });
      press('keyup', 'a', 'KeyA', { shiftKey: true });
      press('keydown', 'b', 'KeyB');
      same([...document.querySelectorAll('.steps-shown li:not(.wait)')].map((x) => x.textContent), ['Game: shift+a', 'Game: b'], 'the modifier too');
      button('Cancel', '#modal').click();
      await until(() => !S.macroRec && $('#modal').hidden, 'closed');
      same(steps(), want, 'as it was');
      // Another window in front: what's typed there is no part of it.
      button('Record…').click();
      await until(() => S.macroRec, 'the recorder once more');
      window.dispatchEvent(new Event('blur'));
      same([S.macroRec, button('Add the steps', '#modal').disabled], [null, true], 'stopped, with nothing to add');
      button('Cancel', '#modal').click();
    });
  },

  async 'keys are recorded by what they type on this keyboard'(page) {
    await page.open();
    await page.run(async () => {
      const key = (key, code, more = {}) => new KeyboardEvent('keydown', { key, code, ...more });
      const name = (...a) => keyName(key(...a));
      // As told by the key itself.
      same([name('z', 'KeyW'), name('Z', 'KeyW', { shiftKey: true }), name('m', 'Semicolon'), name('ü', 'BracketLeft')], ['z', 'z', 'm', 'ü'], 'plain');
      same([name('&', 'Digit1'), name('+', 'BracketRight'), name('<', 'IntlBackslash')], ['&', 'plus', '<'], 'signs');
      // Where Shift or Ctrl changes what's told, by the keyboard's own map.
      keyboardMap = new Map([['KeyW', 'z'], ['Digit1', '&'], ['KeyQ', 'q'], ['KeyC', 'с']]);
      same([name('1', 'Digit1', { shiftKey: true }), name('\x1a', 'KeyW', { ctrlKey: true })], ['&', 'z'], 'with others down');
      // Turkish has an I with a dot and one without, each on a key of its own.
      keyboardMap.set('KeyI', 'ı').set('Quote', 'i');
      same([name('ı', 'KeyI'), name('I', 'KeyI', { shiftKey: true }), name('I', 'KeyI'), name('İ', 'Quote', { shiftKey: true })], ['ı', 'ı', 'ı', 'i'], 'Turkish');
      // A letter that isn't Latin goes by the one that is on the key too.
      same(name('с', 'KeyC', { keyCode: 67 }), 'c', 'Cyrillic');
      keyboardMap = null;
      same([name('!', 'Digit1', { shiftKey: true }), name('w', 'KeyW', { ctrlKey: true, keyCode: 90 }), name('w', 'KeyW', { ctrlKey: true })], ['1', 'z', 'w'], 'without a map');
      same([name('Enter', 'Enter'), name('5', 'Numpad5'), name('F5', 'F5'), name('ArrowUp', 'ArrowUp'), name(' ', 'Space')], ['enter', '5', 'f5', 'up', 'space'], 'the others');

      // On Windows AltGr is Ctrl and Alt together, held for as long as it is. Elsewhere it's a key
      // of its own, and nothing is made up for it.
      const system = (value) => Object.defineProperty(navigator, 'userAgent', { value, configurable: true });
      system('X11; Linux');
      same(modsOf(key('@', 'KeyQ', { modifierAltGraph: true })), { ctrl: false, shift: false, alt: false, win: false }, 'AltGr on Linux');
      system('Windows NT 10.0');
      commit(() => putKey(P(), 9, { key: 9, action: { macro: [{ keys: '' }] } }));
      select({ t: 'key', i: 9 });
      const button = (text, inside = '#panel') => [...document.querySelectorAll(`${inside} button`)].find((b) => b.textContent.toLowerCase() === text.toLowerCase());
      const press = (type, key, code, more = {}) => document.activeElement.dispatchEvent(new KeyboardEvent(type, { key, code, bubbles: true, cancelable: true, ...more }));
      const shown = () => [...document.querySelectorAll('.steps-shown li:not(.wait)')].map((x) => x.textContent);
      button('Record…').click();
      await until(() => S.macroRec, 'the recorder');
      press('keydown', 'Control', 'ControlLeft', { ctrlKey: true });
      press('keydown', 'AltGraph', 'AltRight', { modifierAltGraph: true });
      press('keydown', '@', 'KeyQ', { modifierAltGraph: true });
      press('keyup', '@', 'KeyQ', { modifierAltGraph: true });
      press('keyup', 'AltGraph', 'AltRight');
      same(shown(), ['ctrl+alt+q'], 'AltGr');
      delete navigator.userAgent;
      // A key goes up by the name it went down with.
      press('keydown', 'Escape', 'Escape');
      button('Record again', '#modal').click();
      press('keydown', '&', 'Digit1');
      press('keydown', 'Shift', 'ShiftLeft', { shiftKey: true });
      press('keyup', '1', 'Digit1', { shiftKey: true });
      press('keyup', 'Shift', 'ShiftLeft');
      same(shown(), ['&', 'shift'], 'one key');
      // Esc held down stops it, and only that.
      press('keydown', 'Escape', 'Escape');
      press('keydown', 'Escape', 'Escape', { repeat: true });
      press('keydown', 'Escape', 'Escape', { repeat: true });
      same([S.macroRec, $('#modal').hidden, shown().length], [null, false, 2], 'still there');
      press('keyup', 'Escape', 'Escape');
      press('keydown', 'Escape', 'Escape');
      await until(() => $('#modal').hidden, 'pressed again, it closes');
    });
  },

  async 'keys in a row become steps'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => putKey(P(), 9, { key: 9, action: { macro: [{ game_keys: 'e' }] } }));
      select({ t: 'key', i: 9 });
      [...document.querySelectorAll('#panel button')].find((b) => b.textContent.toLowerCase() === 'keys in a row…').click();
      const [keys, hold, pause] = document.querySelectorAll('#modal input');
      const add = document.querySelector('#modal .btn.primary');
      const type = (box, text) => { box.value = text; box.dispatchEvent(new Event('input')); };
      same(add.disabled, true, 'nothing yet');
      type(keys, 'w nokey');
      same([add.disabled, document.querySelector('#modal .hint.bad')?.textContent.includes('nokey')], [true, true], 'what’s wrong');
      type(keys, 'w, s  d');
      type(hold, 'ctrl');
      type(pause, '40');
      same(document.querySelectorAll('.steps-shown li').length, 8, 'shown');
      add.click();
      await until(() => keyOf(P(), 9).action.macro.length > 1, 'the steps');
      // The macro was for a game already.
      same(keyOf(P(), 9).action.macro, [{ game_keys: 'e' }, { hold_keys: 'ctrl' }, { wait: 40 }, { game_keys: 'w' }, { wait: 40 }, { game_keys: 's' }, { wait: 40 }, { game_keys: 'd' }, { let_go: 'all' }], 'added after');
    });
  },

  async 'plugin actions run as steps, and copies keep their settings'(page) {
    await page.open();
    await page.run(async () => {
      await until(() => S.plugins?.plugins.length, 'the plugins');
      commit(() => putKey(P(), 9, { key: 9, action: { macro: [defaultAction('plugin')] } }));
      select({ t: 'key', i: 9 });
      const step = () => keyOf(P(), 9).action.macro[0].plugin;
      same(step().action, 'com.discord.mute', 'only one that can be a step');
      const state = document.querySelector('#panel [aria-label="Set it to"]');
      state.value = '1';
      state.dispatchEvent(new Event('change'));
      same(step().state, 1, 'its state');
      window.__copied = [];
      copyKey(9);
      S.sel = { t: 'key', i: 10 };
      pasteKey(10);
      const copy = keyOf(P(), 10).action.macro[0].plugin;
      same(copy.id !== step().id, true, 'an id of its own');
      await until(() => window.__copied.some(([, to]) => to === copy.id), 'its settings');
      // Copied any other way, too.
      commit(() => { P().knobs.left.press = clone(keyOf(P(), 9).action); });
      const ids = [];
      walk(P(), (o) => { if (o.plugin) ids.push(o.plugin.id); });
      same(new Set(ids).size, ids.length, 'no id twice');
    });
  },

  async 'a plugin’s own profile is added'(page) {
    await page.open();
    await page.run(async () => {
      await until(() => S.plugins?.plugins.length, 'the plugins');
      select({ t: 'plugins' });
      const button = () => [...document.querySelectorAll('.plugin button')].find((b) => /add its profile/i.test(b.textContent));
      button().click();
      await until(() => S.doc.profiles.some((p) => p.name === 'Discord'), 'the profile');
      await until(() => !document.querySelector('#modal').hidden, 'what came');
      document.querySelector('#modal .btn').click();
      select({ t: 'plugins' });
      same(button(), undefined, 'no button once it’s here');
    });
  },

  async 'what an imported profile does is shown before it’s added'(page) {
    await page.open();
    await page.run(async () => {
      const shown = () => document.querySelector('#modal').textContent;
      const press = async (text) => { [...document.querySelectorAll('#modal button')].find((b) => b.textContent.toLowerCase() === text).click(); await settle(); };
      const count = S.doc.profiles.length;
      const file = (review) => ({ notes: [], profiles: [{ name: 'Theirs', keys: [] }], review });
      window.__import = file([{ level: 'note', text: 'Starts calc.exe.' }]);
      importProfiles('importProfiles');
      await until(() => shown().includes('Starts calc.exe.'), 'a program it starts');
      same(shown().includes('Add it only if you trust'), false, 'no alarm for a note');
      await press('cancel');
      same(S.doc.profiles.length, count, 'profiles after Cancel');
      same(window.__importDone.pop(), { keep: false, settings: [] }, 'what came with them goes');
      const long = `Types “${'x'.repeat(900)} and the end”`;
      window.__import = file([{ level: 'danger', text: long }]);
      importProfiles('importProfiles');
      await until(() => shown().includes(long), 'all of what it types');
      const box = document.querySelector('.modal');
      same(box.scrollWidth <= box.clientWidth, true, 'long text wraps');
      await press('add anyway');
      same(S.doc.profiles.length, count + 1, 'profiles after adding');
      same(window.__importDone.pop().keep, true, 'what came with them stays');
    });
  },

  async 'the search in Settings finds every section, and goes there'(page) {
    await page.open();
    await page.run(async () => {
      commit((d) => { d.obs = {}; d.home_assistant = { url: 'http://ha.local:8123' }; });
      const titles = {};
      for (const [t] of SHEETS) {
        select({ t });
        await settle();
        titles[t] = [...document.querySelectorAll('#panel .section > h3')].map((x) => x.textContent.toLowerCase());
      }
      // Only there at times, or nothing to set.
      const not = ['Support MisterHUB', 'Thanks', 'Node.js', 'On the hub now', 'Free to add'].map((x) => x.toLowerCase());
      const known = (t) => FINDS.filter((x) => x[0] === t).map((x) => x[1].toLowerCase());
      for (const [t] of SHEETS) {
        same(titles[t].filter((x) => !known(t).includes(x) && !not.includes(x)), [], `missing from the search: ${t}`);
        same(known(t).filter((x) => !titles[t].includes(x)), [], `no such section: ${t}`);
      }
      select({ t: 'about' });
      const box = () => document.querySelector('.set-find input');
      const type = (v) => { box().value = v; box().dispatchEvent(new Event('input', { bubbles: true })); };
      const rows = () => [...document.querySelectorAll('.found-row b')].map((x) => x.textContent.toLowerCase());
      type('weath');
      same(rows(), ['weather'], 'part of a word');
      same(document.querySelector('.sheet-body').offsetParent, null, 'the page is out of the way');
      document.querySelector('.found-row').click();
      same([S.sel.t, !!document.querySelector('.section.spot'), !!document.querySelector('.found'), S.find], ['general', true, false, ''], 'there');
      type('tour');
      same(rows(), ['help and ideas'], 'something in a section');
      type('zzz');
      same(rows(), [], 'nothing');
      box().dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      same([box().value, S.sel.t], ['', 'general'], 'Esc clears it and stays');
    });
  },

  async 'steps and menu lines are dragged into another order'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => { P().dial.menu = newMenu(); });
      select({ t: 'dial' });
      await settle();
      const names = () => P().dial.menu.map((m) => m.label);
      const was = names();
      const drag = (from, to) => {
        const rows = document.querySelectorAll('#panel .step-row');
        const dt = new DataTransfer();
        const fire = (el, type) => el.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
        fire(rows[from].querySelector('.grip'), 'dragstart');
        fire(rows[to], 'dragover');
        fire(rows[to], 'drop');
      };
      drag(0, 2);
      same(names(), [was[1], was[2], was[0]], 'the first one last');
      await settle();
      drag(2, 0);
      same(names(), was, 'and back');
    });
  },

  async 'a key shows something of Home Assistant’s'(page) {
    await page.open();
    await page.run(async () => {
      commit((d) => { d.home_assistant = { url: 'http://ha.local:8123' }; });
      renderLibrary();
      const type = async (label, value) => {
        const el = document.querySelector(`#panel [aria-label="${label}"]`);
        el.value = value;
        el.dispatchEvent(new Event('change', { bubbles: true }));
        await settle();
      };
      const list = libraryGroups().find(([g]) => g === 'Home Assistant')[1];
      select({ t: 'key', i: 9 });
      putKey(P(), 9, keyFrom(list.find((a) => a.show === 'home'), 9));
      renderAll();
      await settle();
      await type('Entity', 'sensor.hall');
      same(only(keyOf(P(), 9), ['show', 'entity']), { show: 'home', entity: 'sensor.hall' }, 'the key');
      const face = document.querySelector('[data-live="home"]').textContent;
      if (!face.includes('21.5') || !face.includes('Hall')) throw new Error(`it shows ${face}`);
      await type('Entity', '../config');
      same(keyOf(P(), 9).entity, 'sensor.hall', 'no address is taken for one');
      // A look that goes by one, in the state it's said to be.
      putKey(P(), 8, { key: 8, label: 'x', looks: [{ when: newWhen('home'), color: '#FFAA00' }] });
      select({ t: 'key', i: 8 });
      await settle();
      document.querySelectorAll('#panel details').forEach((d) => { d.open = true; });
      await type('Look 1: state', 'heat');
      same(keyOf(P(), 8).looks[0].when, { home: { entity: 'light.desk', is: 'heat' } }, 'the look');
      // The dial can't say which, so it isn't offered it.
      select({ t: 'dial' });
      await settle();
      same([...document.querySelectorAll('#panel [aria-label="Live reading"] option')].some((o) => o.value === 'home'), false, 'not on the dial');
    });
  },

  async 'a key can act again and again while it’s held'(page) {
    await page.open();
    await page.run(async () => {
      const box = () => document.querySelector('#panel [aria-label="While it’s down"]');
      const show = async (k) => { putKey(P(), 7, { key: 7, ...k }); select({ t: 'key', i: 7 }); await settle(); };
      await show({ action: { volume: 2 } });
      box().value = '75';
      box().dispatchEvent(new Event('change', { bubbles: true }));
      await settle();
      same(keyOf(P(), 7).repeat, 75, 'how often');
      if ([...document.querySelectorAll('#panel')].some((p) => /when held/i.test(p.textContent))) throw new Error('it also offers something for when it’s held');
      box().value = '';
      box().dispatchEvent(new Event('change', { bubbles: true }));
      await settle();
      same(keyOf(P(), 7).repeat, undefined, 'once again');
      for (const other of [{ hold: { volume: 1 } }, { toggle: { color: '#C62828' } }, { confirm: true }, { action: { hold_keys: 'f13' } }]) {
        await show({ action: { volume: 2 }, ...other });
        if (box()) throw new Error(`offered with ${JSON.stringify(other)}`);
      }
    });
  },

  async 'a key that has an app open a page isn’t said to bring it forward'(page) {
    await page.open();
    await page.run(async () => {
      S.os = 'windows';
      const offered = async (run) => {
        putKey(P(), 9, { key: 9, action: { run }, running: 'chrome', app_icon: 'chrome' });
        select({ t: 'key', i: 9 });
        await settle();
        return document.querySelector('#panel').textContent.toLowerCase().includes('bring it forward');
      };
      same(await offered('chrome.exe'), true, 'the app');
      same(await offered(['C:\\Apps\\chrome.exe', 'https://example.com']), false, 'with a page');
      same(await offered(['starts.exe', '--run', 'chrome']), true, 'started by another program');
    });
  },

  async 'what can’t be saved isn’t offered'(page) {
    await page.open();
    await page.run(async () => {
      S.doc.home_assistant = { url: 'http://127.0.0.1:1' };
      renderLibrary();
      select({ t: 'dial' });
      await settle();
      same(fits({ show: 'home' }, 'dial'), false, 'a reading of Home Assistant’s on the dial');
      same(fits({ show: 'home' }, 'key'), true, 'and on a key');
      // By itself: nothing that needs a key, nor an answer to Claude, however deep.
      commit((d) => { d.automatic = [{ when: 'locked', starts: { by_app: { spotify: { media: 'mute' } } }, ends: { macro: [{ claude: 'open' }] } }]; });
      select({ t: 'automatic' });
      await settle();
      const offered = [...document.querySelectorAll('#panel select option')].map((o) => o.value);
      if (offered.includes('deny') || offered.includes('allow')) throw new Error('it can answer Claude');
      const inner = [...document.querySelectorAll('#panel .by-app select')][0];
      if ([...inner.options].some((o) => o.value === 'hold_keys')) throw new Error('it can hold keys');
      S.doc.automatic[0].starts = { keys: 'ctrl+nonsense' };
      same(problems()[0]?.at.sel.t, 'automatic', 'where a mistake is');
      for (const bad of [{ macro: [{ hold_keys: 'ctrl+nonsense', for: 100 }] }, { app_volume: 'C:\\vlc.exe' }]) {
        S.doc.automatic[0].starts = bad;
        same(problems().length, 1, JSON.stringify(bad));
      }
      S.doc.automatic[0].when = { home: { entity: 'light.a' } };
      S.doc.automatic[0].starts = { media: 'mute' };
      renderPanel();
      await settle();
      same([...document.querySelectorAll('#panel input')].map((i) => i.placeholder).filter((p) => p.includes('[object')), [], 'hints in boxes');
      same(document.querySelector('#panel input[aria-label$=": state"]').placeholder, 'on', 'the state it could be in');
      S.doc.automatic[0].starts = { media: 'mute' };
      // A press is taken where there are more jobs.
      select({ t: 'knob', pos: 'left' });
      P().knobs.left = { turn: { volume: 2 }, jobs: [{ turn: { scroll: 1 } }] };
      applyAction({ name: 'Play', action: { media: 'play_pause' } }, { t: 'knob', pos: 'left' });
      same(P().knobs.left.press, undefined, 'its press');
      applyAction({ name: 'Volume', turn: { volume: 5 } }, { t: 'knob', pos: 'left' });
      same(P().knobs.left.turn.volume, 5, 'its turn');
      // Again and again is for one action, not for whatever comes next.
      putKey(P(), 7, { key: 7, action: { volume: 2 }, repeat: 75 });
      select({ t: 'key', i: 7 });
      await settle();
      const what = document.querySelector('#panel .action select');
      what.value = 'media';
      what.dispatchEvent(new Event('change', { bubbles: true }));
      await settle();
      same(keyOf(P(), 7).repeat, undefined, 'its repeat');
      // Suggestions come while someone is in the box.
      S.haEntities = null;
      putKey(P(), 7, { key: 7, show: 'home', entity: 'light.a' });
      select({ t: 'key', i: 7 });
      await settle();
      document.querySelector('[list="ha-entities-of"]').focus();
      S.haEntities = [{ id: 'light.a', name: 'A' }, { id: 'sensor.b', name: 'B' }];
      fillEntities();
      same(document.querySelectorAll('#ha-entities-of option').length, 2, 'suggestions');
    });
  },

  async 'names of the person’s own stay as they are in every language'(page) {
    await page.open('lang=de');
    await page.run(async () => {
      P().name = 'Home';
      for (const sel of [{ t: 'dial' }, { t: 'keypad' }, { t: 'knob', pos: 'left' }, { t: 'wheel', side: 'left' }, { t: 'fader', n: 1 }]) {
        select(sel);
        await settle();
        const said = document.querySelector('#panel .p-sub').textContent;
        if (!said.includes('„Home“')) throw new Error(`${sel.t}: ${said}`);
      }
      const day = new Date(2026, 11, 31).toLocaleDateString(dates(), { dateStyle: 'medium' });
      same(day, '31.12.2026', 'a date');
    });
  },

  // Measured in Windows' own font, which the texts are cut to: others are wider.
  ...Object.fromEntries((process.platform === 'win32' ? ['', 'de', 'es', 'fr', 'ja', 'zh-Hans'] : []).map((lang) => [`choices fit on one line in the smallest window ${lang || 'en'}`, async (page) => {
    await page.size(980, 800);
    await page.open(lang && `lang=${lang}`);
    await page.run(async () => {
      Object.assign(S.doc, { home_assistant: { url: 'http://127.0.0.1:1' }, obs: {}, streamlabs: {}, twitch: { client_id: 'x' }, discord: { client_id: 'x' }, claude: { enabled: true, answer: true } });
      const bad = new Set();
      const look = async () => {
        await settle();
        for (const s of document.querySelectorAll('#panel .seg')) if (s.getBoundingClientRect().height > 44) bad.add([...s.children].map((b) => b.textContent).join(' | '));
      };
      for (const [t] of ACTIONS) {
        putKey(P(), 7, { key: 7, action: defaultAction(t) });
        select({ t: 'key', i: 7 });
        await look();
      }
      putKey(P(), 7, { key: 7, show: 'claude' });
      for (const sel of [{ t: 'key', i: 7 }, { t: 'dial' }, { t: 'knob', pos: 'left' }, { t: 'wheel', side: 'left' }, { t: 'fader', n: 1 }, { t: 'keypad' }, { t: 'base' }]) {
        select(sel);
        await look();
      }
      if (bad.size) throw new Error([...bad].join('; '));
    });
  }])),

  async 'every icon there’s a name for is drawn'(page) {
    await page.open();
    await page.run(async () => {
      const js = await (await fetch('app.js')).text();
      const names = [...js.matchAll(/\bicon\(([^()]*)\)/g), ...js.matchAll(/captionIcon: ([^,]*),/g)].flatMap((m) => [...m[1].replace(/[=!]== '[^']*'/g, '').matchAll(/'([a-zA-Z]+)'/g)].map((x) => x[1]));
      if (names.length < 20) throw new Error('found too few');
      const missing = [...new Set(names)].filter((n) => !ICONS[n]);
      if (missing.length) throw new Error(`no icon: ${missing.join(', ')}`);
    });
  },

  async 'things can be done by themselves'(page) {
    await page.open();
    await page.run(async () => {
      select({ t: 'automatic' });
      await settle();
      const add = async () => { [...document.querySelectorAll('#panel .btn')].find((b) => /add an automatic action/i.test(b.textContent)).click(); await settle(); };
      const pick = async (label, value) => {
        const el = document.querySelector(`#panel [aria-label="${label}"]`);
        el.value = value;
        el.dispatchEvent(new Event('change', { bubbles: true }));
        await settle();
      };
      await add();
      same(S.doc.automatic, [{ when: 'locked', starts: { lights: 'off' }, ends: { lights: 'on' } }], 'the first');
      const offered = [...document.querySelector('#panel [aria-label="When it starts: action"]').options].map((o) => o.value);
      for (const no of ['hold_keys', 'plugin']) if (offered.includes(no)) throw new Error(`${no} is offered`);
      await pick('Automatic action 1: when', 'time');
      await pick('When it ends: action', '');
      same(S.doc.automatic, [{ when: { time: '22:00-07:00' }, starts: { lights: 'off' } }], 'changed');
      // It follows a profile's new name, and lets go of one that's gone.
      commit((d) => { d.profiles.push({ name: 'Night' }); d.automatic[0].starts = { profile: 'Night' }; });
      S.p = S.doc.profiles.length - 1;
      renameProfile('Night', 'Evening');
      same(S.doc.automatic[0].starts, { profile: 'Evening' }, 'renamed');
      select({ t: 'automatic' });
      await settle();
      document.querySelector('#panel [aria-label="Remove automatic action 1"]').click();
      await settle();
      same(S.doc.automatic, undefined, 'removed');
    });
  },

  async 'a knob and the dial get more jobs'(page) {
    await page.open();
    await page.run(async () => {
      const button = (label) => [...document.querySelectorAll('#panel button')].find((b) => [b.textContent.trim(), b.getAttribute('aria-label')].some((x) => x?.toLowerCase() === label.toLowerCase()));
      const heads = () => [...document.querySelectorAll('#panel h3')].map((x) => x.textContent.toLowerCase());
      for (const [sel, of] of [[{ t: 'knob', pos: 'left' }, () => P().knobs.left], [{ t: 'dial' }, () => P().dial]]) {
        select(sel);
        await settle();
        const press = JSON.stringify(of()?.press);
        button('Add a job').click();
        await settle();
        button('Add a job').click();
        await settle();
        const turns = [of().turn, ...of().jobs.map((j) => j.turn)].map((t) => JSON.stringify(t));
        same(new Set(turns).size, 3, 'each does something else');
        if (!heads().includes('press') || document.querySelector('#panel').textContent.includes('A press mutes')) throw new Error('what a press does isn’t said');
        const last = JSON.stringify(of().jobs[1]);
        button('Move job 2 up').click();
        await settle();
        same(JSON.stringify(of().jobs[0]), last, 'the second is first');
        button('Remove job 1').click();
        await settle();
        button('Remove job 1').click();
        await settle();
        same(finalDoc().profiles[S.p][sel.t === 'dial' ? 'dial' : 'knobs'].jobs, undefined, 'none left');
        same(JSON.stringify(of().press), press, 'its press is back');
      }
    });
  },

  async 'the panel beside the hub has the settings or the list, and is dragged wider'(page) {
    await page.open();
    const look = () => page.run(async () => {
      select({ t: 'none' });
      select({ t: 'key', i: 0 });
      await settle();
      const [a, b] = ['#stage', '#panel'].map((s) => document.querySelector(s).getBoundingClientRect());
      // What the key does, then its title and icon: all without scrolling.
      const seen = ['h3', '.action select', 'textarea', '.icon-field, .image-field'].filter((s) => { const r = document.querySelector(`#panel ${s}`)?.getBoundingClientRect(); return r?.height && r.bottom <= b.bottom; }).length;
      return { beside: b.left >= a.right - 1, seen, wide: b.width, tall: b.height };
    });
    const drag = (key) => page.run(`() => { document.querySelector('#grip').dispatchEvent(new KeyboardEvent('keydown', { key: '${key}', bubbles: true, cancelable: true })); }`);
    const one = await look();
    if (!one.beside || one.seen < 4) throw new Error(`at 1240 × 800: ${JSON.stringify(one)}`);
    await drag('ArrowLeft');
    if ((await look()).wide <= one.wide) throw new Error('it didn’t get wider');
    await page.size(980, 640);
    const small = await look();
    if (!small.beside) throw new Error('it isn’t beside the hub at 980 × 640');
    await page.run(async () => {
      const shows = () => [document.querySelector('#panel').offsetParent !== null, document.querySelector('#library').offsetParent !== null];
      const tab = (text) => [...document.querySelectorAll('#side-tabs button')].find((b) => b.textContent.toLowerCase() === text.toLowerCase());
      select({ t: 'none' });
      same([shows(), !!tab('Key 1')], [[false, true], false], 'nothing selected');
      document.querySelector('[data-key="0"]').click();
      same(shows(), [true, false], 'a key that does something');
      tab('Actions').click();
      same([shows(), S.sel], [[false, true], { t: 'key', i: 0 }], 'the list, with the key still selected');
      tab('Key 1').click();
      same(shows(), [true, false], 'its settings again');
      // An empty key wants an action, and the next one after it.
      document.querySelector('[data-key="9"]').click();
      same(shows(), [false, true], 'an empty key');
      const find = (name) => libraryGroups().flatMap(([, l]) => l).find((a) => a.name === name);
      applyAction(find('Lock the PC'), { t: 'key', i: 9 });
      same([keyHas(keyOf(P(), 9)), shows()], [true, [false, true]], 'the list stays');
      applyAction(find('Open a program'), { t: 'key', i: 10 });
      same(shows(), [true, false], 'one that needs a program');
    });
  },

  async 'keys and the dial show the hub’s own pictures'(page) {
    await page.open();
    await page.run(async () => {
      const shown = () => document.querySelectorAll('#stage .pic:not([hidden])').length;
      await until(() => shown() === 16, 'the pictures');
      const asked = () => window.__asked.splice(0);
      const first = asked();
      same(first.find((a) => a.key?.show === 'cpu')?.live.kind, 'cpu', 'a reading comes with its key');
      const img = document.querySelector('[data-key="0"] .pic');
      commit((d) => { d.profiles[0].keys[0].color = '#112233'; });
      same(document.querySelector('[data-key="0"] .pic') === img, true, 'the same picture, so it doesn’t blink');
      await until(() => window.__asked.some((a) => a.key?.color === '#112233'), 'the change');
      same(asked().length, 1, 'only what changed is asked for');
      commit((d) => { d.profiles[0].keys[0].image = 'gone.png'; });
      await until(() => shown() === 15, 'the page’s own drawing where there’s no picture');
    });
  },

  async 'a style draws Tabler icons solid, or with thicker lines'(page) {
    await page.open();
    await page.run(async () => {
      S.icons = { ...S.icons, outline: [['backpack', 'EF47'], ['crop', 'EA85'], ['player-play', 'ED46']], filled: [['heart', 'F67C']], drawn: { 'tabler:backpack': window.__solid['tabler:backpack'] } };
      iconFonts();
      const kind = (name) => (iconEl(name).matches('svg.solid') ? 'solid' : iconEl(name).matches('.thicker') ? 'thicker' : 'as it is');
      const names = ['tabler:backpack', 'tabler:player-play', 'tabler:crop', 'tabler-filled:heart'];
      same(names.map(kind), ['as it is', 'as it is', 'as it is', 'as it is'], 'classic');
      commit((d) => { d.profiles[0].keypad = { ...d.profiles[0].keypad, style: 'glow' }; });
      same(names.map(kind), ['solid', 'solid', 'thicker', 'as it is'], 'in a style');
    });
  },

  async 'a style is for a whole profile, and for every one when asked'(page) {
    await page.open();
    await page.run(async () => {
      select({ t: 'keypad' });
      const tile = (name) => [...document.querySelectorAll('.style-tile')].find((b) => b.textContent.toLowerCase().includes(name));
      same(tile('classic').getAttribute('aria-checked'), 'true', 'as it was');
      same(!!document.querySelector('.lib-icon svg.solid'), false, 'thin icons');
      tile('gradient').click();
      same(S.doc.profiles.map((p) => p.keypad?.style), ['gradient', undefined, undefined], 'this one');
      same(!!document.querySelector('.lib-icon svg.solid'), true, 'solid icons in the list');
      [...document.querySelectorAll('#panel button')].find((b) => /every profile/i.test(b.textContent)).click();
      same(S.doc.profiles.map((p) => p.keypad?.style), ['gradient', 'gradient', undefined], 'every one, the last from its base');
      select({ t: 'key', i: 3 });
      const seg = () => [...document.querySelectorAll('#panel .seg button')].filter((b) => /^(ring|graph|number)$/i.test(b.textContent));
      same(seg().map((b) => [b.textContent, b.getAttribute('aria-checked')]), [['Ring', 'true'], ['Graph', 'false']], 'how a level is drawn');
      seg()[1].click();
      same(keyOf(P(), 3).gauge, 'graph');
      select({ t: 'keypad' });
      tile('classic').click();
      same('style' in (P().keypad || {}), false, 'classic is no style');
      commit((d) => { d.profiles[0].keypad = { style: 'glow' }; S.p = 2; }, { panel: true });
      tile('classic').click();
      same(P().keypad, { style: 'classic' }, 'unless its base has one');
    });
  },

  async 'a gallery profile takes the style of the one on show'(page) {
    await page.open();
    await page.run(async () => {
      const shared = { name: 'Blender', base: 'Shared base', keypad: { key_color: '#111111' }, keys: [] };
      const base = { name: 'Shared base', keys: [] };
      addWithBases(shared, [base]);
      same([P().name, P().keypad], ['Blender', { key_color: '#111111' }], 'as it was, without a style');
      commit((d) => { d.profiles[0].keypad = { style: 'gradient' }; S.p = 0; });
      addWithBases(shared, [{ ...base, name: 'Another base' }]);
      const added = S.doc.profiles.slice(-2).map((p) => p.keypad);
      same(added, [{ style: 'gradient' }, { style: 'gradient', key_color: '#111111' }], 'with one, its base too');
      S.p = 0;
      addWithBases({ ...shared, keypad: { style: 'glow' } }, []);
      same(P().keypad, { style: 'glow' }, 'unless it has its own');
    });
  },

  async 'the Lighting page shows the hub, and a click on it picks its lights'(page) {
    await page.open();
    await page.run(async () => {
      select({ t: 'lighting' });
      await settle();
      same(!!document.querySelector('.light-stage #stage .board'), true, 'the hub on the page');
      document.querySelector('[data-ctl="knob:left"]').click();
      same(S.lightModule, 'knobs', 'the knobs');
      const pick = (name) => [...document.querySelectorAll('.effects button')].find((b) => b.textContent.toLowerCase() === name).click();
      pick('wave');
      same(S.doc.lighting.knobs, { effect: 'wave' }, 'their effect');
      same(document.querySelectorAll('.knob .fx-wave').length, 3, 'shown on the knobs');
      same(document.querySelectorAll('.edge.fx-static').length, 1, 'and not on the base');
      document.querySelector('.sheet-done').click();
      same(!!document.querySelector('.main > #stage'), true, 'the hub back in its place');
    });
  },

  async 'the list is found by everyday words, and with Ctrl+F'(page) {
    await page.open();
    await page.run(async () => {
      select({ t: 'none' });
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, bubbles: true, cancelable: true }));
      const box = document.querySelector('.lib-search');
      same(document.activeElement === box, true, 'Ctrl+F goes to the search');
      const names = LIBRARY.flatMap(([, list]) => list.map((a) => a.name));
      const extra = ['Lights off / on', 'Record', 'Stream', 'Stay on this profile', 'A Claude Code session', 'Allow what Claude asks', 'Deny what Claude asks', 'Switch something on or off', 'What something reads', 'Brighter or dimmer', 'Turn on a scene', ...LIVE.map(([, name]) => name)];
      same(Object.keys(ALSO).filter((n) => !names.includes(n) && !extra.includes(n)), [], 'words for things that aren’t there');
      const finds = async (q, name) => {
        box.value = q;
        box.dispatchEvent(new Event('input'));
        await settle();
        const found = [...document.querySelectorAll('.lib-item .lib-name')].map((e) => e.textContent.toLowerCase());
        if (!found.includes(name.toLowerCase())) throw new Error(`“${q}” finds ${JSON.stringify(found)}, not ${name}`);
      };
      for (const [q, name] of [['snip', 'Screenshot'], ['louder', 'Volume up'], ['volume knob', 'Volume'], ['mute', 'Microphone on / off'], ['launch', 'Open a program'], ['up volume', 'Volume up']]) await finds(q, name);
    });
  },

  async 'starting with Windows, a hub that isn’t there and Cooler Master’s own app'(page) {
    await page.open('mods=none');
    await page.run(async () => {
      same(document.querySelector('.no-hub')?.textContent.includes('USB cable'), true, 'what to do without a hub');
      window.__masterhub = true;
      await pollDevices();
      same(document.querySelector('#banner').textContent.includes('quit MasterHUB'), true, 'the other app’s notice');
      window.__masterhub = false;
      await pollDevices();
      same(document.querySelector('#banner').hidden, true, 'the notice is gone with the app');
      select({ t: 'general' });
      await settle();
      const press = async () => { [...document.querySelectorAll('#panel [role=switch]')].find((b) => /start with windows/i.test(b.textContent)).click(); await settle(); };
      await press();
      same(window.__autostart, true, 'starts with Windows');
      await press();
      same(window.__autostart, false, 'no longer does');
    });
  },

  async 'the tour shows once'(page) {
    await page.open('tour');
    await page.run(async () => {
      await until(() => document.querySelector('.tour'), 'the tour');
      [...document.querySelectorAll('.tour button')].find((b) => /skip/i.test(b.textContent)).click();
      await until(() => !document.querySelector('.tour'), 'its end');
    });
    await page.open('tour');
    await page.run(async () => {
      await new Promise((r) => { setTimeout(r, 600); });
      if (document.querySelector('.tour')) throw new Error('it came back');
    });
  },

  async 'every control has a name'(page) {
    await page.open();
    const bad = await page.run(async () => {
      const found = new Set();
      await everywhere((where) => { for (const x of nameless(document.body)) found.add(`${x}  (${where})`); });
      return [...found];
    });
    if (bad.length) throw new Error(`no name:\n  ${bad.slice(0, 15).join('\n  ')}`);
  },

};
const LINK = '0123456789abcdef0123456789abcdef';
Object.assign(TESTS, {
  async 'the ideas scroll inside the window, down to the last one'(page) {
    for (const [w, h] of [[1240, 800], [900, 600]]) {
      await page.size(w, h);
      await page.open();
      await page.run(async () => {
        browseIdeas();
        await until(() => document.querySelector('.ideas'), 'the ideas');
        const inside = (el) => { const r = el.getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; };
        same(inside([...document.querySelectorAll('.modal button')].pop()), true, 'the Close button is in the window');
        const list = document.querySelector('.ideas');
        list.scrollTop = list.scrollHeight;
        same(inside([...list.querySelectorAll('.gallery-card')].pop()), true, 'the last idea can be reached');
      });
    }
  },

  async 'on screen: the page seals as MisterHUB does, and as Node does'() {
    const Seal = vm.runInNewContext(`${fs.readFileSync(path.join(SRC, 'on_screen/ui/seal.js'), 'utf8')};Seal`, { TextEncoder, crypto: crypto.webcrypto });
    const same = (a, b, what) => { if (a !== b) throw new Error(`${what}: ${a}, not ${b}`); };
    const hex = (b) => Buffer.from(b).toString('hex');
    // seal.rs checks MisterHUB's side against the same file.
    const e = JSON.parse(fs.readFileSync(path.join(__dirname, 'seal.json'), 'utf8'));
    const both = `${e.nonce} ${e.mine}`;
    same(Seal.proof(e.key, both), e.proof, 'proof');
    same(Seal.ownKey(e.key, both), e.own, 'own key');
    const keys = Seal.session(e.key, both);
    for (const to of ['to', 'from']) {
      const [seal, open] = [Seal.way(keys[to]), Seal.way(keys[to])];
      for (const [plain, sealed] of e[to]) {
        same(hex(seal.seal(Buffer.from(plain))), sealed, to);
        same(Buffer.from(open.open(Buffer.from(sealed, 'hex'))).toString(), plain, 'back again');
      }
    }
    // Whatever's in it and however long, with the numbers most likely to go wrong too.
    for (const fill of [null, 0, 255]) {
      const key = fill === null ? crypto.randomBytes(32) : Buffer.alloc(32, fill);
      const [seal, open] = [Seal.way(key), Seal.way(key)];
      for (let n = 0; n < 400; n++) {
        const plain = fill === null ? crypto.randomBytes(n === 399 ? 70000 : n) : Buffer.alloc(n, fill);
        const iv = Buffer.alloc(12);
        iv.writeUInt32LE(n, 4);
        const c = crypto.createCipheriv('chacha20-poly1305', key, iv, { authTagLength: 16 });
        const want = Buffer.concat([c.update(plain), c.final(), c.getAuthTag()]);
        same(hex(seal.seal(plain)), hex(want), `${n} bytes`);
        same(hex(open.open(want)), hex(plain), `${n} bytes back`);
      }
    }
    // Nothing that was touched, cut short, repeated or left out.
    const key = crypto.randomBytes(32);
    const from = Seal.way(key);
    const [first, second] = [from.seal(Buffer.from('first')), from.seal(Buffer.from('second'))];
    for (let i = 0; i < first.length; i++) {
      const bad = Buffer.from(first);
      bad[i] ^= 1;
      same(Seal.way(key).open(bad), null, 'touched');
      same(Seal.way(key).open(first.subarray(0, i)), null, 'cut short');
    }
    same(Seal.way(key).open(second), null, 'one left out');
    const to = Seal.way(key);
    same(Buffer.from(to.open(first)).toString(), 'first', 'as sent');
    same(to.open(first), null, 'said again');
  },

  async 'on screen: only what MisterHUB sealed is believed'(page) {
    await page.openHub(`#${LINK}`);
    await page.run(async () => {
      const profile = () => document.querySelector('#profile-name').textContent;
      // Said in the open by someone else on the network.
      const first = window.__ws;
      first.open({ t: 'state', profile: 'wrong' });
      first.open({ t: 'no' });
      first.open({ t: 'hello', nonce: 'n2' });
      await settle();
      same([profile(), document.querySelector('#hub').hidden, window.__ws === first], ['media', false, true], 'as it was');
      // Changed on the way: it hangs up and starts again, with other keys.
      const bad = first.to.seal(new TextEncoder().encode('{"t":"state","profile":"wrong"}'));
      bad[3] ^= 1;
      const before = window.__sent.find((j) => j.proof);
      window.__sent.length = 0;
      first.raw(bad);
      await until(() => window.__ws !== first && window.__sent.some((j) => j.proof), 'another connection');
      const after = window.__sent.find((j) => j.proof);
      same([after.nonce !== before.nonce, after.proof !== before.proof, profile()], [true, true, 'media'], 'afresh');
    });
  },

  async 'on screen: a phone links with its link, and has its own key after'(page) {
    await page.openHub(`new#${LINK}`);
    const got = await page.run(() => ({ mine: window.__sent[0].nonce, proof: window.__sent[0].proof, hash: location.hash, kept: localStorage.getItem('key') }));
    const mac = (what) => crypto.createHmac('sha256', LINK).update(`MisterHUB ${what} n1 ${got.mine}`).digest('hex');
    const own = mac('phone').slice(0, 32);
    const want = { mine: got.mine, proof: mac('page'), hash: '', kept: own };
    if (JSON.stringify(got) !== JSON.stringify(want)) throw new Error(JSON.stringify(got));
    // It comes back by itself, with its own key, and stops when that's no good any more.
    await page.run(async () => {
      const before = window.__ws;
      window.__sent.length = 0;
      before.close();
      await until(() => window.__ws !== before && window.__sent.some((j) => j.proof), 'coming back');
      window.__refuse = true;
      window.__ws.close();
      await until(() => document.querySelector('#hub').hidden, 'the hub going');
      same(document.querySelector('#note').textContent.startsWith('This link no longer works.'), true, 'what it says');
    });
  },

  async 'on screen: keys, dial, knobs, wheels and faders'(page) {
    await page.openHub(`#${LINK}`);
    await page.run(async () => {
      const $ = (s) => document.querySelector(s);
      const sent = () => window.__sent.splice(0).filter((j) => !j.hi);
      const at = (el, dx = 0, dy = 0) => { const r = el.getBoundingClientRect(); return { clientX: r.x + r.width / 2 + dx, clientY: r.y + r.height / 2 + dy }; };
      const fire = (el, type, where) => el.dispatchEvent(new PointerEvent(type, { bubbles: true, button: 0, pointerId: 1, ...where }));
      sent();
      const play = $('[aria-label="Play"]');
      fire(play, 'pointerdown', at(play));
      same(sent(), [{ down: 'key:0' }], 'down');
      fire(play, 'pointerup', at(play));
      same(sent(), [{ up: 'key:0' }], 'up');
      same(document.querySelectorAll('.key:not(:disabled)').length, 2, 'keys to press');
      // Let go of when the page goes away, so nothing stays held.
      fire(play, 'pointerdown', at(play));
      dispatchEvent(new Event('blur'));
      same(sent(), [{ down: 'key:0' }, { up: 'key:0' }], 'leaving');
      play.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      play.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, repeat: true }));
      play.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', bubbles: true }));
      same(sent(), [{ down: 'key:0' }, { up: 'key:0' }], 'the keyboard');

      // A quarter turn round the dial is six notches, and no press.
      const dial = $('#dial .round');
      const r = dial.getBoundingClientRect().width * 0.4;
      fire(dial, 'pointerdown', at(dial, r, 0));
      for (let a = 0; a <= 91; a += 7) fire(dial, 'pointermove', at(dial, r * Math.cos(a * Math.PI / 180), r * Math.sin(a * Math.PI / 180)));
      fire(dial, 'pointerup', at(dial, 0, r));
      const turned = sent();
      same(turned.every((j) => j.turn === 'dial'), true, 'only turned');
      same(turned.reduce((n, j) => n + j.by, 0), 6, 'notches');
      // A tap in the middle is a press, and staying there holds it.
      fire(dial, 'pointerdown', at(dial));
      fire(dial, 'pointerup', at(dial));
      await until(() => window.__sent.length > 1, 'the tap');
      same(sent(), [{ down: 'dial' }, { up: 'dial' }], 'a tap');
      fire(dial, 'pointerdown', at(dial));
      await until(() => window.__sent.length, 'the hold');
      same(sent(), [{ down: 'dial' }], 'held');
      fire(dial, 'pointerup', at(dial));
      same(sent(), [{ up: 'dial' }], 'let go');
      dial.dispatchEvent(new WheelEvent('wheel', { deltaY: -100, bubbles: true, cancelable: true }));
      same(sent(), [{ turn: 'dial', by: 1 }], 'the mouse wheel');

      // What a press changes may take the control (or the key) away from under the finger.
      fire(dial, 'pointerdown', at(dial));
      await until(() => window.__sent.length, 'the hold');
      window.__state({ dial: { name: 'Other', turn: true, press: true, screen: true } });
      fire(play, 'pointerdown', at(play));
      window.__state({ keys: Array(15).fill(null) });
      same(sent(), [{ down: 'dial' }, { up: 'dial' }, { down: 'key:0' }, { up: 'key:0' }], 'let go of with it');
      window.__state({ dial: { name: 'Volume', turn: true, press: true, screen: true } });

      $('[aria-label="Turn left: Volume"]').click();
      $('#knobs [aria-label="Turn right: Volume"]').click();
      $('[aria-label="Turn right: Scroll"]').click();
      same(sent(), [{ turn: 'dial', by: -1 }, { turn: 'knob:left', by: 1 }, { turn: 'wheel:right', by: 1 }], 'the arrows');
      same(!!$('[aria-label^="Middle knob"]'), false, 'a knob that does nothing');

      const [spotify, other] = document.querySelectorAll('.fader input');
      same([spotify.value, other.getAttribute('aria-label')], ['40', 'Fader 3'], 'the faders');
      spotify.value = 70;
      spotify.dispatchEvent(new Event('input'));
      await until(() => window.__sent.some((j) => j.fader), 'the fader');
      same(sent(), [{ fader: 1, level: 70 }], 'the fader');
      $('#after').click();
      $('#profile').click();
      [...document.querySelectorAll('#profiles button')][1].click();
      same(sent(), [{ page: 1 }, { profile: 'edit' }], 'page and profile');
      same(nameless(document.body).length, 0, 'controls without a name');
    });
  },

  async 'on screen: the lights are the hub’s'(page) {
    await page.openHub(`#${LINK}`);
    await page.run(async () => {
      const lit = (el) => { const l = document.querySelector(el + ' .lit'); return [l.className, l.style.getPropertyValue('--L')]; };
      const all = (effect, color) => ({ effect, color, level: 100 });
      const knobs = (l) => ({ 'knob:left': l, 'knob:middle': l, 'knob:right': l });
      window.__state({ lights: { base: all('static', '#ff0000'), ...knobs(all('wave', null)), faders: {} } });
      same(lit('#glow'), ['lit fx-static', '#ff0000'], 'the base');
      same(lit('#knobs')[0], 'lit fx-wave', 'the knobs');
      window.__state({ lights: { base: { effect: 'off', color: null, level: 0 }, ...knobs(all('static', '#00ff00')), faders: {} } });
      same([lit('#glow')[0], lit('#knobs')], ['lit fx-off', ['lit fx-static', '#00ff00']], 'once they change');
    });
  },

  async 'on screen: pictures the right way up, however the hub stands, at any size'(page) {
    await page.openHub(`#${LINK}`);
    const check = () => page.run(async () => {
      // Red on top as made for a hub lying flat; on the left once it stands up.
      const c = document.createElement('canvas');
      c.width = c.height = 144;
      const g = c.getContext('2d');
      const show = async (vertical) => {
        window.__state({ vertical });
        g.fillStyle = '#00f';
        g.fillRect(0, 0, 144, 144);
        g.fillStyle = '#f00';
        // MisterHUB turns pictures a quarter clockwise for a hub that stands: the top is right.
        if (vertical) g.fillRect(72, 0, 72, 144); else g.fillRect(0, 0, 144, 72);
        const jpeg = new Uint8Array(await (await new Promise((r) => { c.toBlob(r, 'image/jpeg'); })).arrayBuffer());
        const place = vertical ? 3 : 0;
        const all = new Uint8Array(jpeg.length + 2);
        all.set([place, 2]);
        all.set(jpeg, 2);
        window.__ws.say(all.buffer);
        const key = document.querySelectorAll('.key')[place];
        const on = key.querySelector('canvas');
        await until(() => on.width === 144, 'the picture');
        const px = (y) => [...on.getContext('2d').getImageData(72, y, 1, 1).data].map((v) => v > 128);
        same([px(20), px(120)], [[true, false, false, true], [false, false, true, true]], 'top and bottom');
        // Key 3 is in the fourth column: standing up that's the second row, at the left.
        same(key.style.gridArea, vertical ? '2 / 1' : '1 / 1', 'its place');
      };
      await show(false);
      await show(true);
      // Laid flat again, what's there already turns with it.
      window.__state({ vertical: false });
      const px = [...document.querySelectorAll('.key')[3].querySelector('canvas').getContext('2d').getImageData(120, 72, 1, 1).data].map((v) => v > 128);
      same(px, [true, false, false, true], 'turned back');
    });
    await check();
    for (const [w, h] of [[375, 667], [667, 375], [1024, 768], [260, 220], [400, 640]]) {
      await page.size(w, h);
      await page.run(async () => {
        for (const vertical of [false, true]) {
          window.__state({ vertical });
          await settle();
          const at = `${innerWidth}×${innerHeight}${vertical ? ' standing' : ''}`;
          same(document.documentElement.scrollWidth <= innerWidth, true, `${at}: fits sideways`);
          const k = document.querySelector('.key').getBoundingClientRect();
          const pad = document.querySelector('#pad').getBoundingClientRect();
          same(Math.abs(k.width - k.height) < 1.5, true, `${at}: square keys`);
          same(pad.left >= 0 && pad.right <= innerWidth && pad.top >= 48, true, `${at}: the whole pad is there`);
          same(k.width >= 36, true, `${at}: large enough to hit`);
        }
      });
    }
  },
});
for (const [width, lang] of [[900, 'en'], [900, 'de'], [1240, 'fr']]) {
  TESTS[`nothing sticks out sideways: ${width} px, ${lang}`] = async (page) => {
    await page.size(width, 640);
    await page.open(`lang=${lang}`);
    const bad = await page.run(async () => {
      const found = new Set();
      await everywhere((where) => {
        const p = document.querySelector('#panel');
        if (p.scrollWidth > p.clientWidth) found.add(`the panel by ${p.scrollWidth - p.clientWidth} px at ${where}`);
        const by = document.documentElement.scrollWidth - innerWidth;
        if (by > 0) found.add(`the page by ${by} px at ${where}`);
      });
      return [...found];
    });
    if (bad.length) throw new Error(bad.slice(0, 10).join('\n'));
  };
}
for (const lang of LANGUAGES) {
  TESTS[`everything is translated: ${lang}`] = async (page) => {
    await page.open(`lang=${lang}`);
    const missed = await page.run(async () => {
      same(T.lang === 'en', false, 'still in English');
      const found = new Map();
      let where = '';
      const lookUp = window.tr;
      window.tr = (s) => {
        const got = lookUp(s);
        const t = typeof s === 'string' ? s.trim() : '';
        // The same in both languages is fine, as long as the file says so.
        if (got === s && /\p{L}{2}/u.test(t) && !T.words.has(t) && fillIn(t, 0) == null && !found.has(t)) found.set(t, where);
        return got;
      };
      await everywhere((w) => { where = `after ${w}`; });
      where = 'the words the list is searched by';
      Object.values(ALSO).forEach((s) => window.tr(s));
      where = 'no hub';
      S.devices = [];
      renderStage();
      return [...found];
    });
    const bad = missed.filter(([t]) => !NAMES.test(t));
    if (bad.length) throw new Error(`not in ${lang}.json:\n  ${bad.slice(0, 200).map(([t, w]) => `${JSON.stringify(t)}  (${w})`).join('\n  ')}`);
  };
}

/* -------------------------------------------------------------- run them */

TESTS['a timer at rest says what a press starts'] = async (page) => {
  await page.open();
  await page.run(() => {
    S.live ||= {};
    same(liveNow('timer', false, null, null, 25).value, '25:00', 'on a key');
    same(liveNow('timer', true, null, null, 90).value, '1:30:00', 'more than an hour');
    same(liveNow('timer', false, null, null, null).value, '\u2013', 'one that starts nothing');
  });
};

/* The window comes up in its own language, not in English first. */
TESTS['its words are there before it’s drawn'] = async (page) => {
  await page.open('lang=fr&slowwords');
  await page.run(() => same(T.lang, 'fr', 'drawn in'));
};

/* Holding, asking, pinning, and what didn't work. */
Object.assign(TESTS, {
  async 'looks go by an app, the time or a level'(page) {
    await page.open();
    await page.run(async () => {
      const box = (label) => document.querySelector(`#panel [aria-label="${label}"]`);
      const set = (label, v, type = 'change') => { const el = box(label); el.value = v; el.dispatchEvent(new Event(type, { bubbles: true })); };
      const when = () => keyOf(P(), 9).looks[0].when;
      commit(() => putKey(P(), 9, { key: 9, label: 'x', looks: [{ when: 'mic_muted', color: '#C62828' }] }));
      select({ t: 'key', i: 9 });
      await settle();
      set('Look 1: when', 'app');
      set('Look 1: app', 'Chrome.exe: YouTube');
      same(when(), { app: 'chrome: YouTube' }, 'an app');
      set('Look 1: app', 'C:\\x.exe');
      same(when(), { app: 'chrome: YouTube' }, 'a path isn’t one');
      set('Look 1: when', 'time');
      same(when(), { time: '22:00-07:00' });
      set('Look 1: from', '18:30');
      same(when(), { time: '18:30-07:00' }, 'from');
      set('Look 1: to', '18:30');
      same(when(), { time: '18:30-07:00' }, 'never the same');
      set('Look 1: when', 'cpu_over');
      set('Look 1: level', '55', 'input');
      same(when(), { cpu_over: 55 });
      set('Look 1: level', '100', 'input');
      same(when(), { cpu_over: 55 }, 'nothing is over 100 %');
      set('Look 1: when', 'muted');
      same(when(), 'muted');
      select({ t: 'general' });
    });
  },

  async 'several apps, and a monitor’s inputs'(page) {
    await page.open('faders');
    await page.run(async () => {
      const box = (label) => document.querySelector(`#panel [aria-label="${label}"]`);
      const type = (label, v) => { const el = box(label); el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); };
      const chip = (text) => [...document.querySelectorAll('#panel .inputs button')].find((b) => b.textContent === text);
      commit(() => { P().faders = { 1: { sets: { app_volume: '' } } }; });
      select({ t: 'fader', n: 1 });
      type('App', 'spotify, vlc ,');
      same(P().faders[1].sets, { app_volume: ['spotify', 'vlc'] }, 'a group');
      same(problems().length, 0);
      type('App', 'spotify, ');
      same(P().faders[1].sets, { app_volume: 'spotify' }, 'one');
      type('App', 'spotify, C:\\vlc.exe');
      same(problems().length, 1, 'a path is a problem');
      type('App', 'spotify');
      commit(() => putKey(P(), 9, { key: 9, action: defaultAction('monitor_input') }));
      select({ t: 'key', i: 9 });
      await settle();
      const input = () => keyOf(P(), 9).action.monitor_input;
      chip('USB-C').click();
      same(input(), { input: ['dp1', 'hdmi1', 'usbc'] });
      chip('DisplayPort 1').click();
      chip('HDMI 1').click();
      same(input(), { input: 'usbc' }, 'one is no list');
      chip('USB-C').click();
      same(input(), { input: 'usbc' }, 'never none');
      const m = box('Which monitor');
      m.value = '2';
      m.dispatchEvent(new Event('change', { bubbles: true }));
      same(input(), { input: 'usbc', monitor: 2 });
    });
  },

  async 'why the hub is on its profile, and keeping it there'(page) {
    await page.open();
    await page.run(async () => {
      const why = document.querySelector('#why');
      await until(() => !why.hidden, 'the reason');
      same(why.textContent, 'The profile for when no app has its own');
      const pin = () => why.querySelector('button');
      same(pin().getAttribute('aria-pressed'), 'false');
      pin().click();
      await until(() => pin().getAttribute('aria-pressed') === 'true', 'the pin');
      same(window.__calls.includes('pin'), true);
      window.MH.input({ t: 'why', why: { because: 'app', app: 'code' } });
      same(why.textContent, 'Because code is in front');
      // Another profile is being edited than the hub shows: it isn't about that one.
      S.p = 1;
      renderAll();
      same(why.hidden, true);
    });
  },

  async 'what didn’t work is said on its key'(page) {
    await page.open();
    await page.run(async () => {
      await until(() => !document.querySelector('#why').hidden, 'the hub’s profile');
      select({ t: 'key', i: 4 });
      const note = () => document.querySelector('#panel .key-failed');
      same(note(), null);
      window.MH.input({ t: 'failed', key: 4, text: 'OBS isn’t running' });
      same(note().textContent.includes('OBS isn’t running'), true);
      same(document.querySelector('#toast').textContent, 'Key 5 didn’t work: OBS isn’t running');
      select({ t: 'key', i: 5 });
      same(note(), null, 'another key');
      select({ t: 'key', i: 4 });
      note().querySelector('button').click();
      same(note(), null, 'dismissed');
    });
  },
});

/* What 0.3.8 put right. */
Object.assign(TESTS, {
  async 'what’s set in one box stays when another is changed'(page) {
    await page.open('faders');
    const wrong = await page.run(async () => {
      const bad = [];
      const boxes = () => [...document.querySelectorAll('#panel input, #panel select')]
        .filter((el) => ['text', 'number', 'select-one'].includes(el.type) && el.checkVisibility() && !el.disabled);
      const name = (el) => el.getAttribute('aria-label') || el.placeholder;
      const read = () => boxes().map((el) => `${name(el)} = ${el.value}`);
      const known = { Service: 'switch.toggle', Entity: 'switch.desk', 'Extra data': '{"level":7}', Shortcut: 'ctrl+k', 'Game hotkey': 'ctrl+k', App: 'spotify', Arguments: '-a', Light: 'light.hall' };
      const change = (el) => {
        if (el.type === 'select-one') return;
        const n = Number(el.value || el.placeholder) || 0;
        el.value = el.type === 'number' ? String(n + 1 <= Number(el.max || 1e9) ? n + 1 : n - 1) : known[name(el)] || 'something';
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
      };
      // Every box of the panel in turn, none of them drawn again between: then all of it is.
      const check = async (what) => {
        await settle();
        const had = boxes().length;
        for (let i = 0; i < boxes().length && i < 12; i++) change(boxes()[i]);
        const shown = read();
        renderPanel();
        if (boxes().length === had && JSON.stringify(read()) !== JSON.stringify(shown)) bad.push(`${what}: ${shown.join(', ')}\n    kept: ${read().join(', ')}`);
      };
      commit((d) => { d.obs = {}; d.streamlabs = {}; d.twitch = { client_id: 'a' }; d.discord = { client_id: '1' }; d.home_assistant = { url: 'http://ha.local' }; });
      const actions = [...ACTIONS.map(([t]) => defaultAction(t)).filter(Boolean),
        { midi: { cc: 1, value: 9 } }, { sound: { file: 'a.wav', volume: 40 } }, { close: 'app_in_front' }, { app_volume: 'mute' }, { app_volume: { app: 'x', step: 5 } },
        ...OBS_DO.map(([k]) => ({ obs: OBS_NEW[k] || k })), ...SL_DO.map(([k]) => ({ streamlabs: OBS_NEW[k] || k })), ...TWITCH_DO.map(([k]) => ({ twitch: TWITCH_NEW[k] || k }))];
      for (const action of actions) {
        commit(() => putKey(P(), 9, { key: 9, icon: 'play', action: clone(action) }));
        select({ t: 'none' });
        select({ t: 'key', i: 9 });
        await check(JSON.stringify(action));
      }
      for (const sets of [{ midi: { cc: 7 } }, { obs: 'Mic' }, { app_volume: 'x' }]) {
        commit(() => { P().faders = { 1: { sets } }; });
        select({ t: 'none' });
        select({ t: 'fader', n: 1 });
        await check(`a fader with ${JSON.stringify(sets)}`);
      }
      return bad;
    });
    if (wrong.length) throw new Error(wrong.join('\n'));
  },

  async 'a choice made after typing keeps what was typed'(page) {
    await page.open();
    await page.run(async () => {
      const box = (label) => document.querySelector(`#panel [aria-label="${label}"]`);
      const type = (label, v) => { const el = box(label); el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); };
      const button = (text) => [...document.querySelectorAll('#panel button')].find((b) => b.textContent.toLowerCase() === text);
      const pick = (label, v) => { const el = box(label); el.value = v; el.dispatchEvent(new Event('change', { bubbles: true })); };
      const start = async (action) => { commit(() => putKey(P(), 9, { key: 9, action })); select({ t: 'none' }); select({ t: 'key', i: 9 }); await settle(); };
      const now = () => keyOf(P(), 9).action;
      await start({ close: 'app_in_front' });
      type('App', 'spotify');
      button('force quit').click();
      same(now(), { close: { app: 'spotify', force: true } }, 'which app is closed');
      await start({ app_volume: 5 });
      type('App', 'spotify');
      button('mute / unmute').click();
      same(now(), { app_volume: { app: 'spotify', step: 'mute' } }, 'which app is muted');
      await start({ brightness: 10 });
      type('Brightness change', '25');
      pick('Which monitor', '2');
      same(now(), { brightness: { monitor: 2, step: 25 } }, 'how much a monitor changes');
      await start({ sound: 'a.wav' });
      type('Sound file', 'b.wav');
      pick('Pressed again while it plays', 'restart');
      same(now().sound.file, 'b.wav', 'the sound');
    });
  },

  async 'a key dragged onto another page goes there'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => { const p = P(); delete p.keys; p.pages = [{ keys: [{ key: 0, label: 'One', action: { volume: 1 } }] }, { keys: [{ key: 0, label: 'Two', action: { volume: 2 } }] }]; });
      renderAll();
      const fire = (el, type) => el.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: new DataTransfer() }));
      const key = (i) => document.querySelector(`.board [data-key="${i}"]`);
      const tab = (n) => document.querySelectorAll('.page-tabs [role=tab]')[n];
      const has = () => P().pages.map((g) => (g.keys || []).map((k) => `${k.key} ${k.label}`));
      fire(key(0), 'dragstart');
      fire(tab(1), 'dragover');
      same(curPage(), 1, 'the page opened under it');
      fire(key(7), 'dragover');
      fire(key(7), 'drop');
      same(has(), [[], ['0 Two', '7 One']], 'to an empty key');
      fire(key(7), 'dragstart');
      fire(tab(0), 'dragover');
      fire(key(3), 'drop');
      same(has(), [['3 One'], ['0 Two']], 'and back');
      fire(key(3), 'dragstart');
      fire(tab(1), 'dragover');
      // Onto the same place of the other page, where another key is: they change places.
      fire(key(0), 'drop');
      same(has(), [['3 Two'], ['0 One']], 'onto another key');
      fire(key(0), 'dragstart');
      fire(tab(0), 'dragover');
      fire(document.querySelector('#side'), 'drop');
      same(has(), [['3 Two'], []], 'dropped beside the hub, it’s cleared');
    });
  },

  async 'renaming a profile keeps its page, and the hub on it'(page) {
    await page.open();
    await page.run(async () => {
      S.p = 1; renderAll();
      openPage(1);
      window.__calls.length = 0;
      renameProfile('edit', 'cutting');
      same([P().name, curPage()], ['cutting', 1], 'the page');
      await until(() => window.__calls.includes('save') && window.__calls.indexOf('showOnHub', window.__calls.indexOf('save')) > 0, 'the hub being asked for it once it’s saved');
    });
  },

  async 'a broken config is said on any page'(page) {
    await page.open();
    await page.run(async () => {
      select({ t: 'advanced' });
      window.__broken = 'expected a value at line 3';
      await load();
      const says = document.querySelector('.fatal');
      same([!!says, says?.checkVisibility()], [true, true], 'what’s wrong is shown');
      window.__broken = null;
      [...says.querySelectorAll('button')].pop().click();
      await until(() => document.querySelector('.board'), 'the hub again');
    });
  },

  async 'the X closes the window, a dialog open or not'(page) {
    await page.open();
    await page.run(async () => {
      browseIdeas();
      await until(() => document.querySelector('.ideas'), 'the ideas');
      window.__calls.length = 0;
      MH.requestClose();
      await until(() => window.__calls.includes('close'), 'closing');
      same(document.querySelector('#modal').hidden, true, 'the dialog goes');
    });
    await page.open('save=fail');
    await page.run(async () => {
      commit((d) => { d.lighting = { effect: 'wave' }; });
      MH.requestClose();
      await until(() => document.querySelector('#modal .modal'), 'the question');
      same(/Access is denied/.test(document.querySelector('#modal').textContent), true, 'why it can’t be saved');
      window.__calls.length = 0;
      MH.requestClose();
      await settle();
      same([!!document.querySelector('#modal .modal'), window.__calls.includes('close')], [true, false], 'a question is still asked');
    });
  },

  async 'what stops saving is named, marked and one click away'(page) {
    await page.open();
    await page.run(async () => {
      S.p = 1; renderAll();
      commit(() => { P().pages[1].keys = [{ key: 6, label: 'Bad', action: { keys: 'ctrl+foo' } }]; });
      await save(false, true);
      const marked = () => document.querySelector('.board [data-key="6"]').classList.contains('wrong');
      openPage(1);
      same(marked(), true, 'marked where it is');
      openPage(0);
      same([marked(), document.querySelectorAll('.page-tabs [role=tab]')[1].classList.contains('wrong')], [false, true], 'and on its page’s tab');
      const b = document.querySelector('#banner');
      same(/edit, page 2, key 7: .*foo/i.test(b.textContent), true, `the key is named: ${b.textContent}`);
      [...b.querySelectorAll('button')].find((x) => /show/i.test(x.textContent)).click();
      same([S.p, curPage(), S.sel], [1, 1, { t: 'key', i: 6 }], 'where it goes');
      same(document.querySelector('.board [data-key="6"]').classList.contains('wrong'), true, 'marked on the hub');
    });
  },

  async 'OBS is tried with the password just typed, and says plainly what went wrong'(page) {
    await page.open();
    await page.run(async () => {
      commit((d) => { d.obs = {}; });
      select({ t: 'connections' });
      await settle();
      const box = () => document.querySelector('#panel input[aria-label="Password"]');
      box().value = 'hunter2';
      box().dispatchEvent(new Event('input', { bubbles: true }));
      renderPanel();
      same(box().value, 'hunter2', 'still there when the page is drawn again');
      [...document.querySelectorAll('#panel button')].find((x) => x.textContent === 'Test').click();
      await until(() => window.__obsTest, 'the test');
      same(window.__obsTest.password, 'hunter2', 'the password tried');
      await until(() => /OBS/.test(document.querySelector('#toast').textContent), 'the answer');
      same(document.querySelector('#toast').textContent, 'OBS: OBS didn’t answer', 'what it says');
    });
  },

  async 'the buttons in the edited list are their own for the keyboard'(page) {
    await page.open();
    await page.run(async () => {
      select({ t: 'key', i: 9 });
      S.side = 'list'; S.lib.edit = true; renderSide(); renderLibrary();
      const was = JSON.stringify(P());
      const eye = document.querySelector('.lib-ctls button');
      eye.focus();
      eye.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
      same(JSON.stringify(P()), was, 'the selected key');
    });
  },

  async 'pasting a look brings a clock’s time zone'(page) {
    await page.open();
    await page.run(async () => {
      commit(() => { putKey(P(), 9, { key: 9, show: 'clock', zone: 'Tokyo Standard Time' }); });
      copyKey(9);
      pasteKey(10, true);
      same(keyOf(P(), 10), { key: 10, show: 'clock', zone: 'Tokyo Standard Time' }, 'the clock');
    });
  },

  async 'names stay as they were written, and labels are in title case'(page) {
    await page.open();
    await page.run(async () => {
      same(['Show 2 modules that aren’t connected', 'Every 3 minutes', 'Hold for 100 ms', '3 x 5', 'Delete 2 pages'].map(titleCase),
        ['Show 2 Modules That Aren’t Connected', 'Every 3 Minutes', 'Hold for 100 ms', '3 x 5', 'Delete 2 Pages'], 'labels');
      renameProfile('media', 'my music for work');
      select({ t: 'profile' });
      same(document.querySelector('#panel .p-title').textContent, 'my music for work', 'the profile’s heading');
      S.p = 1; renderAll();
      S.side = 'list'; select({ t: 'none' });
      same([...document.querySelectorAll('.lib-name')].some((x) => x.textContent === 'Go to “my music for work”'), true, 'in the list');
    });
  },

  async 'no control has the browser’s own look'(page) {
    await page.open();
    const bad = await page.run(async () => {
      const out = new Set();
      const look = (where) => document.querySelectorAll('button, input, select, textarea').forEach((el) => {
        el.closest('details')?.setAttribute('open', '');
        if (el.checkVisibility() && /inset|outset/.test(getComputedStyle(el).borderTopStyle)) out.add(`${where}: ${el.outerHTML.slice(0, 120)}`);
      });
      await everywhere(async (where) => look(where));
      for (const [open, sel] of [[() => pickIcon('play'), '.icon-picker'], [() => browseGallery('app'), '.gallery-card'], [() => newProfile(), '#modal input']]) {
        open();
        await until(() => document.querySelector(sel), sel);
        look(sel);
        document.querySelector('#modal .buttons .btn').click();
        await settle();
      }
      return [...out];
    });
    if (bad.length) throw new Error(bad.slice(0, 10).join('\n'));
  },

  async 'the gallery opens on what is installed here, with its groups beside it'(page) {
    await page.open();
    await page.run(async () => {
      const call = MH.call;
      const one = (title, group, kind = 'app', more = {}) => ({ id: title, title, about: `What ${title} does`, group, kind, apps: [], ...more });
      S.apps = [{ id: 'x', name: 'Zed', program: 'zed' }, { id: 'steam', name: 'Doom™', program: null }];
      S.doc.profiles[0].name = 'Officer';
      MH.call = async (c, a) => (c === 'galleryList' ? [one('Slack', 'Calls'), one('Chat', 'Calls', 'app', { logo: 'https://x/y.png', apps: ['chat', 'zed: Chat'] }), one('Word 10', 'Office'), one('Word 2', 'Office', 'app', { tested: true }), one('Zed', 'Office', 'app', { apps: ['zed'] }), one('Doom', 'Shooters', 'game', { about: 'Opens the office' }), one('Officer', 'Shooters', 'game', { name: 'Officer' })] : call(c, a));
      const names = () => [...document.querySelectorAll('#modal .gallery-card strong')].map((x) => x.textContent);
      const side = () => [...document.querySelectorAll('#modal .gallery-side button')].map((b) => b.textContent);
      const on = () => document.querySelector('#modal .gallery-side .on').firstChild.textContent;
      const press = (text) => [...document.querySelectorAll('#modal .gallery-side button')].find((b) => b.firstChild.textContent.toLowerCase() === text).click();
      const find = (text) => { const s = document.querySelector('#modal input[type=search]'); s.value = text; s.dispatchEvent(new Event('input')); };
      browseGallery('app');
      await until(() => names().length, 'the gallery');
      same([on().toLowerCase(), names()], ['suggested', ['Zed', 'Slack']], 'what’s installed, then what needs no app');
      same(side().map((x) => x.toLowerCase()), ['suggested2', 'all5', 'calls2', 'office3'], 'the groups of apps');
      press('office');
      same([names(), document.querySelectorAll('#modal .gallery-group').length], [['Word 2', 'Word 10', 'Zed'], 1], 'one group, sorted');
      same([...document.querySelectorAll('#modal .gallery-card .badge')].map((x) => x.closest('.gallery-card').querySelector('strong').textContent), ['Word 2'], 'the one that was tried');
      find('slack');
      same([names(), !!document.querySelector('#modal .gallery-side .on')], [['Slack'], false], 'a search looks in every group');
      find('office');
      const heads = () => [...document.querySelectorAll('#modal .gallery-group')].map((x) => x.textContent.toLowerCase());
      same([heads(), names()], [['apps3', 'games2'], ['Word 2', 'Word 10', 'Zed', 'Officer', 'Doom']], 'both halves, names first');
      same(side().map((x) => x.toLowerCase()), ['suggested2', 'all5', 'calls2', 'office3'], 'the counts stay');
      find('10 word');
      same(names(), ['Word 10'], 'words in any order');
      find('nothing like it');
      same(document.querySelector('#modal .lib-none').textContent, 'No profile has that name.', 'none');
      find('');
      same(on().toLowerCase(), 'office', 'and gives the group back');
      find('slack');
      press('office');
      same([names().length, document.querySelector('#modal input[type=search]').value], [3, ''], 'a group ends the search');
      document.querySelectorAll('#modal .gallery-tabs button')[1].click();
      same([on().toLowerCase(), names()], ['suggested', ['Doom', 'Officer']], 'a launcher’s game is known by its name');
      same([...document.querySelectorAll('#modal .badge')].map((x) => x.textContent), ['Added'], 'the one that’s here already');
      same([profileApp({ apps: ['zed: Chat'], icon: 'mic' }), profileApp({ apps: ['zed: Chat'] })?.name], [null, 'Zed'], 'a shared program stands only for a profile without an icon');
    });
  },

  async 'cancelling a gallery profile goes back to the gallery, as it was left'(page) {
    await page.open();
    await page.run(async () => {
      const call = MH.call;
      const many = (kind) => Array.from({ length: 60 }, (_, i) => ({ id: `${kind}${i}`, title: `${kind} ${i}`, about: 'About it', group: 'All', kind, apps: [] }));
      let refuse = null;
      MH.call = async (c, a) => {
        if (c === 'galleryList') return [...many('app'), ...many('game')];
        if (c === 'galleryGet') {
          if (refuse) throw new Error(refuse);
          return { title: a.id, about: 'x', profile: { name: a.id, keys: [] }, bases: [], review: [], notes: [] };
        }
        return call(c, a);
      };
      const $m = (sel) => document.querySelector(`#modal ${sel}`);
      const button = (text) => [...document.querySelectorAll('#modal .buttons button')].find((b) => b.textContent.toLowerCase() === text.toLowerCase());
      const cards = () => [...document.querySelectorAll('#modal .gallery-card')];
      const count = S.doc.profiles.length;
      browseGallery('app');
      await until(() => cards().length === 60, 'the gallery');
      document.querySelectorAll('#modal .gallery-tabs button')[1].click();
      const search = $m('input[type=search]');
      search.value = 'game';
      search.dispatchEvent(new Event('input'));
      same(cards().length, 60, 'found');
      $m('.gallery-list').scrollTop = 200;
      const at = $m('.gallery-list').scrollTop;
      same(at > 0, true, 'it scrolls');
      const there = async (what) => {
        await until(() => cards().length === 60, what);
        same($m('input[type=search]').value, 'game', `${what}: the search`);
        same($m('.gallery-tabs .on').textContent.startsWith('Games'), true, `${what}: the tab`);
        same($m('.gallery-list').scrollTop, at, `${what}: the place`);
        same(document.activeElement, cards()[14], `${what}: the keyboard`);
      };
      cards()[14].click();
      await until(() => button('Cancel'), 'the profile');
      button('Cancel').click();
      await there('after Cancel');
      cards()[14].click();
      await until(() => button('Cancel'), 'the profile');
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
      await there('after Escape');
      // One that couldn't be fetched too.
      refuse = 'No network.';
      cards()[14].click();
      await until(() => button('Try again'), 'the reason');
      button('Close').click();
      await there('after a failure');
      refuse = null;
      // Something else came up over it: the gallery doesn't push that away.
      cards()[14].click();
      await until(() => button('Cancel'), 'the profile');
      newProfile();
      await settle();
      same($m('h2').textContent, 'New Profile', 'what came up stays');
      button('Cancel').click();
      await settle();
      same(document.querySelector('#modal').hidden, true, 'and nothing after it');
      // Settings was asked for another page: that closes it for good.
      browseGallery('app');
      await until(() => cards().length === 60, 'the gallery');
      cards()[0].click();
      await until(() => button('Cancel'), 'the profile');
      dialog.close();
      await settle();
      same(document.querySelector('#modal').hidden, true, 'put away');
      // Close leaves, and so does adding one.
      browseGallery('app');
      await until(() => cards().length === 60, 'the gallery');
      button('Close').click();
      await settle();
      same(document.querySelector('#modal').hidden, true, 'closed');
      same(S.doc.profiles.length, count, 'nothing added so far');
      browseGallery('app');
      await until(() => cards().length === 60, 'the gallery');
      cards()[3].click();
      await until(() => button('Add profile'), 'the profile');
      button('Add profile').click();
      await until(() => S.doc.profiles.length > count, 'the profile');
      await settle();
      same(document.querySelector('#modal').hidden, true, 'done');
      same(P().name, 'app3');
    });
  },

  async 'the gallery says it’s being fetched, and what went wrong'(page) {
    await page.open();
    await page.run(async () => {
      let answer;
      const call = MH.call;
      MH.call = (c, a) => (c === 'galleryList' ? new Promise((yes, no) => { answer = { yes, no }; }) : call(c, a));
      browseGallery('app');
      await until(() => document.querySelector('#modal .modal'), 'a dialog at once');
      same(/loading/i.test(document.querySelector('#modal').textContent), true, 'what it says');
      await until(() => answer, 'the asking');
      answer.no(new Error('No network.'));
      await until(() => /No network/.test(document.querySelector('#modal').textContent), 'the reason');
      const again = answer;
      [...document.querySelectorAll('#modal button')].find((x) => /try again/i.test(x.textContent)).click();
      await until(() => answer !== again, 'asking again');
      answer.yes([{ id: 'x', title: 'Zoom', about: 'Calls', group: 'Calls', apps: [] }]);
      await until(() => document.querySelector('.gallery-card'), 'the gallery');
      // Closed before it came: it doesn't come back over something else.
      document.querySelector('#modal .buttons .btn').click();
      browseGallery('app');
      await until(() => document.querySelector('#modal .loading'), 'the wait');
      document.querySelector('#modal .buttons .btn').click();
      const late = answer;
      newProfile();
      await settle();
      late.yes([]);
      await settle();
      same(document.querySelector('#modal h2').textContent, 'New Profile', 'what’s open stays');
    });
  },

  async 'nothing runs off the window: long names, many pages'(page) {
    await page.size(980, 640);
    await page.open();
    await page.run(async () => {
      renameProfile('media', 'A very long profile name for editing videos in DaVinci Resolve');
      select({ t: 'lighting' });
      await settle();
      const panel = document.querySelector('#panel');
      same(panel.scrollWidth <= panel.clientWidth, true, 'the Lighting page fits');
      const at = () => document.querySelector('.sheet-tabs button').getBoundingClientRect().left;
      const places = new Set();
      for (const [t] of SHEETS) { select({ t }); places.add(Math.round(at())); }
      same(places.size, 1, 'the tabs stay in their place');
      commit(() => { const p = P(); delete p.keys; p.pages = Array.from({ length: 16 }, (_, i) => ({ name: `Page about ${i}` })); });
      select({ t: 'none' });
      const inside = (el) => { const r = el.getBoundingClientRect(); const w = document.querySelector('#stage').getBoundingClientRect(); return r.left >= w.left && r.right <= w.right && document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) === el; };
      same(inside(document.querySelector('.page-tabs .add')), true, 'a page can be added');
      openPage(14);
      await settle();
      same(inside(document.querySelector('.page-tabs .on')), true, 'the page open is in view');
      same(inside(document.querySelector('.page-tabs .add')), true, 'and so is adding one');
    });
  },

  async 'news at the top is in the language in use'(page) {
    await page.open('update&tilt&lang=de');
    await page.run(async () => {
      await until(() => !document.querySelector('#banner').hidden, 'the news');
      await settle();
      const b = document.querySelector('#banner').textContent;
      same(/is out|Update Now|What’s New|The base|Don’t warn/i.test(b), false, `no English left: ${b}`);
    });
  },

  async 'the parts to light fit in every language'(page) {
    await page.size(980, 640);
    try {
      for (const lang of ['en', ...LANGUAGES]) {
        await page.open(`lang=${lang}`);
        await page.run(`async () => {
          await until(() => (T.lang || 'en') === '${lang}', '${lang}');
          select({ t: 'lighting' });
          await settle();
          const parts = [...document.querySelectorAll('.light-to .seg:last-of-type button')];
          same(parts.length > 3, true, 'the parts');
          same(parts.filter((b) => b.scrollWidth > b.clientWidth).map((b) => b.textContent), [], 'cut off in ${lang}');
        }`);
      }
    } finally {
      await page.size(1240, 800);
    }
  },

  async 'no English is left in the names of keys, their labels and the lights'(page) {
    await page.open('lang=de');
    await page.run(async () => {
      await until(() => T.lang === 'de', 'German');
      const said = (i) => document.querySelector(`.board [data-key="${i}"]`).title;
      same(/Zeigt (Uhr|Uhrzeit)$/.test(said(5)), true, `the clock: ${said(5)}`);
      select({ t: 'lighting' });
      const lights = document.querySelector('.light-now').textContent;
      same([/Static/.test(lights), /Statisch #1E88E5, Helligkeit 80/.test(lights)], [false, true], `the lights: ${lights}`);
      const next = libraryGroups().flatMap(([, list]) => list).find((a) => a.name === 'Next track');
      applyAction(next, { t: 'key', i: 9 });
      same(/Next/.test(keyOf(P(), 9).label), false, `its label: ${keyOf(P(), 9).label}`);
      commit((d) => { d.profiles[1].name = 'Music'; });
      S.p = 1;
      select({ t: 'profile' });
      same(document.querySelector('#panel .p-title').textContent, 'Music', 'a name that is also a word');
    });
  },

  async 'on screen: a connection gone quiet is said, and made again'(page) {
    await page.openHub(`#${LINK}`);
    await page.run(async () => {
      const first = window.__ws;
      await new Promise((r) => { setTimeout(r, 2300); });
      same(window.__ws === first, true, 'one that answers is kept');
      window.__deaf = true;
      const from = Date.now();
      while (window.__ws === first && Date.now() - from < 12000) await new Promise((r) => { setTimeout(r, 100); });
      same(window.__ws !== first, true, 'another connection');
    });
  },

  async 'on screen: knobs stand level, named or not'(page) {
    await page.size(390, 844);
    await page.openHub(`#${LINK}`);
    await page.run(async () => {
      const tops = [...document.querySelectorAll('#knobs .round')].map((el) => Math.round(el.getBoundingClientRect().top));
      same([tops.length, new Set(tops).size], [2, 1], 'the knobs');
      same([...document.querySelectorAll('.fader .name')].map((x) => x.textContent), ['Spotify', 'Fader 3'], 'the faders’ names');
    });
  },
});

/** A test's hold on its page. */
function pageAt(at, hub, { send }) {
  return {
    /** The hub on screen, with `query` (and a key after a #). */
    async openHub(query) {
      await send('Page.navigate', { url: `${hub}?${query}` });
      for (let i = 0; ; i++) {
        const ready = await send('Runtime.evaluate', { expression: "!!document.querySelector('#bar:not([hidden])') && !!window.__sent", returnByValue: true }).catch(() => null);
        if (ready?.result?.value) break;
        if (i > 200) throw new Error('the hub didn’t come up');
        await sleep(50);
      }
      await this.run(helpers);
    },
    size: (width, height) => send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false }),
    async run(fn) {
      const r = await send('Runtime.evaluate', { expression: `(${fn})()`, awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
      return r.result.value;
    },
    async open(query = '') {
      // The time tells this load from the one before.
      const was = await send('Runtime.evaluate', { expression: 'performance.timeOrigin', returnByValue: true });
      await send('Page.navigate', { url: `${at}?${query}` });
      for (let i = 0; ; i++) {
        const ready = await send('Runtime.evaluate', {
          expression: `performance.timeOrigin !== ${was.result.value} && typeof S !== 'undefined' && !!S.doc && !!document.querySelector('#stage .board')`, returnByValue: true,
        }).catch(() => null);
        if (ready?.result?.value) break;
        if (i > 200) throw new Error('the page didn’t come up');
        await sleep(50);
      }
      await this.run(helpers);
    },
  };
}

async function main() {
  if (process.argv.includes('--serve')) {
    await serve(4791);
    console.log('http://127.0.0.1:4791/');
    return;
  }
  const server = await serve(0);
  const hubServer = await serve(0, HUB_FILES, HUB_POLICY);
  const hub = `http://127.0.0.1:${hubServer.address().port}/`;
  const at = `http://127.0.0.1:${server.address().port}/`;
  const browser = await openBrowser();
  const only = process.argv[2];
  const queue = Object.entries(TESTS).filter(([name]) => !only || name.includes(only));
  let failed = 0;
  /** Take tests off the queue, each in a page of its own, until there are none. */
  const work = async () => {
    for (let next = queue.shift(); next; next = queue.shift()) {
      const [name, test] = next;
      const from = Date.now();
      const tab = await browser.page();
      try {
        const page = pageAt(at, hub, tab);
        await page.size(1240, 800);
        await test(page);
        if (tab.errors.length) throw new Error(`errors in the page:\n  ${tab.errors.slice(0, 5).join('\n  ')}`);
        console.log(`ok      ${name} (${Date.now() - from} ms)`);
      } catch (e) {
        failed++;
        console.log(`FAILED  ${name}\n${String(e.message).replace(/^/gm, '    ')}`);
      }
      await tab.close();
    }
  };
  try {
    await Promise.all(Array.from({ length: Math.min(4, os.availableParallelism()) }, work));
  } finally {
    await browser.close();
    server.close();
    hubServer.close();
  }
  console.log(failed ? `${failed} failed` : 'All passed.');
  process.exitCode = failed ? 1 : 0;
}

main().catch((e) => { console.error(e); process.exit(1); });
