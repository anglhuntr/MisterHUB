// Tests of the Settings window, in a browser with a made-up MisterHUB behind it (mock.js).
//
//   node tests/settings/run.js            run them (Node 22 or later, and Chrome or Edge)
//   node tests/settings/run.js --serve    only serve the page, to look at: ?lang=de, ?tour, ?faders
//
// BROWSER names the browser to use, if it isn't in one of the usual places.
'use strict';
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const SRC = path.join(__dirname, '../../crates/misterhub-daemon/src');
const LANGUAGES = fs.readdirSync(path.join(SRC, 'i18n')).filter((f) => f.endsWith('.json')).map((f) => path.basename(f, '.json'));

/* ---------------------------------------------------------------- the page */

const icons = [...fs.readFileSync(path.join(SRC, 'icons.rs'), 'utf8').matchAll(/c\(\s*"([\w-]+)",\s*0x([0-9A-Fa-f]+),\s*"([\w:-]+)"/g)]
  .map((m) => ({ name: m[1], windows: m[2].toUpperCase(), tabler: m[3] }));

const FILES = {
  '/': () => ['text/html', fs.readFileSync(path.join(SRC, 'settings/ui/index.html'), 'utf8')
    .replace('<script src="app.js">', '<script src="mock.js"></script><script src="app.js">')],
  '/app.js': () => ['text/javascript', fs.readFileSync(path.join(SRC, 'settings/ui/app.js'))],
  '/app.css': () => ['text/css', fs.readFileSync(path.join(SRC, 'settings/ui/app.css'))],
  '/mock.js': () => ['text/javascript', `window.__common = ${JSON.stringify(icons)};\n${fs.readFileSync(path.join(__dirname, 'mock.js'), 'utf8')}`],
  ...Object.fromEntries(LANGUAGES.map((l) => [`/i18n/${l}.json`, () => ['application/json', fs.readFileSync(path.join(SRC, `i18n/${l}.json`))]])),
};

function serve(port) {
  const server = http.createServer((q, r) => {
    const file = FILES[new URL(q.url, 'http://x').pathname];
    if (!file) { r.writeHead(404); r.end(); return; }
    const [type, body] = file();
    r.writeHead(200, { 'content-type': type, 'cache-control': 'no-store' });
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
  ], { stdio: 'ignore' });
  const portFile = path.join(dir, 'DevToolsActivePort');
  let address;
  for (let i = 0; !address; i++) {
    if (i > 200) throw new Error('the browser didn’t start');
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
    commit((d) => { d.obs = {}; d.streamlabs = {}; d.twitch = { client_id: 'abc' }; d.discord = { client_id: '123' }; d.home_assistant = { url: 'http://ha.local:8123' }; });
    for (const [t] of SHEETS) { select({ t }); await settle(); await visit(`the ${t} page`); }
    select({ t: 'none' });
    for (const sel of [{ t: 'none' }, { t: 'keypad' }, { t: 'dial' }, { t: 'knob', pos: 'left' }, { t: 'wheel', side: 'left' }]) {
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
    actions.push({ lighting: 'profile' }, { sound: 'stop' }, { sound: { folder: 'Sounds', volume: 40 } }, { close: { app: 'spotify', force: true } });
    actions.push(...OBS_DO.map(([k]) => ({ obs: OBS_NEW[k] || k })), { obs: { source: 'Webcam', scene: 'Desk', show: true } });
    actions.push(...SL_DO.map(([k]) => ({ streamlabs: OBS_NEW[k] || k })), ...TWITCH_DO.map(([k]) => ({ twitch: TWITCH_NEW[k] || k })), { twitch: { marker: 'Boss fight' } },
      ...DISCORD_DO.map(([k]) => ({ discord: k === 'join' ? { join: '' } : k })), { discord: { join: '9', name: 'Lounge' } });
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
  };
}

/** What is the same in every language: names, keys, colours, addresses, files. */
const NAMES = /^(ms|media|play|zoom|(ctrl|shift|alt|win)\+[\w+]+|#[0-9A-F]{6}|\w+:(\/\/|\\).*|[\w-]+\.exe|toggle|light\.\w+|\{.*\}|spotify|Mic\/Aux|.*\n.*|OBS Studio|OBS|Home Assistant|MIDI|MisterHUB|MasterHUB|MasterCTRL|Stream Deck|Tabler Icons|Discord|Spotify|Claude.*|GitHub|Windows|macOS|Linux|English|Español|Français|Deutsch|日本語|简体中文)$/;

const TESTS = {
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
      const no = [...document.querySelectorAll('#panel .field')].filter((f) => /open|close it/i.test(f.querySelector('label')?.textContent || ''))
        .map((f) => [...f.querySelectorAll('.seg button')].find((b) => b.textContent === 'No'));
      same(no.length, 2, 'the two switches');
      no[0].click();
      [...document.querySelectorAll('#panel .field')].find((f) => /close it/i.test(f.querySelector('label')?.textContent || ''))
        .querySelector('.seg button:last-child').click();
      same([keyOf(P(), 9).running, keyOf(P(), 9).hold], [undefined, undefined], 'both off');
    });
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
for (const [width, lang] of [[900, 'en'], [900, 'de'], [1240, 'fr']]) {
  TESTS[`nothing sticks out sideways: ${width} px, ${lang}`] = async (page) => {
    await page.size(width, 640);
    await page.open(`lang=${lang}`);
    const bad = await page.run(async () => {
      const found = new Set();
      await everywhere((where) => {
        const p = document.querySelector('#panel');
        if (p.scrollWidth > p.clientWidth + 1) found.add(`the panel by ${p.scrollWidth - p.clientWidth} px at ${where}`);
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
      return [...found];
    });
    const bad = missed.filter(([t]) => !NAMES.test(t));
    if (bad.length) throw new Error(`not in ${lang}.json:\n  ${bad.slice(0, 40).map(([t, w]) => `${JSON.stringify(t)}  (${w})`).join('\n  ')}`);
  };
}

/* -------------------------------------------------------------- run them */

/** A test's hold on its page. */
function pageAt(at, { send }) {
  return {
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
        const page = pageAt(at, tab);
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
  }
  console.log(failed ? `${failed} failed` : 'All passed.');
  process.exitCode = failed ? 1 : 0;
}

main().catch((e) => { console.error(e); process.exit(1); });
