// MisterHUB settings page. Edits the config as JSON (the same shape as config.toml) and
// hands it to MisterHUB to write; see settings/mod.rs for the other side.
'use strict';

/* ------------------------------------------------------------------ bridge */

const MH = (() => {
  let next = 1;
  const waiting = new Map();
  // The key MisterHUB gave this page alone: a message without it is ignored.
  const post = (msg) => window.ipc.postMessage(JSON.stringify({ ...msg, key: window.__mhKey }));
  return {
    call(cmd, args = null) {
      return new Promise((resolve, reject) => {
        const id = next++;
        waiting.set(id, { resolve, reject });
        post({ id, cmd, args });
      });
    },
    send(cmd) { post({ id: 0, cmd, args: null }); },
    reply(id, ok, value) {
      const w = waiting.get(id);
      if (!w) return;
      waiting.delete(id);
      ok ? w.resolve(value) : w.reject(new Error(value));
    },
    requestClose() { requestClose(); },
    live(readings) { S.live = readings; refreshLive(); followHub(); },
    input(e) { showInput(e); },
  };
})();
window.MH = MH;

/* ------------------------------------------------------------------ dom helpers */

const $ = (s, r = document) => r.querySelector(s);

/* ------------------------------------------------------------------ languages */

/*
 * The window is written in English. In another language, every piece of text it puts on the
 * page (through h(), or tr() where it sets text itself) is looked up in that language's file:
 * English → translation, with {0}, {1}… standing for the parts filled in. Names and labels the
 * person wrote go on the page through raw(), so they are never translated.
 */
const T = { lang: 'en', machine: false, words: new Map(), patterns: new Map(), loose: [], merged: new Map() };

/** Text the person wrote (a name, a label): shown as it is, in any language. */
const raw = (s) => document.createTextNode(s == null ? '' : String(s));

/** How dates are written: as this computer does, in the language in use. */
const dates = () => navigator.languages.find((l) => l.split('-')[0] === T.lang.split('-')[0]) || T.lang;

/** `s` in the language in use. */
function tr(s) {
  if (T.lang === 'en' || typeof s !== 'string') return s;
  const t = s.trim();
  if (!t || !/\p{L}/u.test(t)) return s;
  const got = T.words.get(t) ?? fillIn(t, 0);
  if (got == null) return s;
  return t === s ? got : s.replace(t, () => got);
}

/** Text with parts filled in, such as “Delete “Music”…”, by its pattern. The parts are kept as
 * they are, or translated too when they are the window's own words (not quoted names). */
function fillIn(t, depth) {
  // The most particular pattern that fits, whether it starts with words or with a part:
  // “{0}: drag onto the hub{1}” before “Open {0}”.
  const key = t.slice(0, 2);
  let list = T.merged.get(key);
  if (!list) {
    const head = T.patterns.get(key);
    list = head ? [...head, ...T.loose].sort((a, b) => b.size - a.size) : T.loose;
    T.merged.set(key, list);
  }
  for (const p of list) {
    const m = p.re.exec(t);
    if (!m) continue;
    return p.to.replace(/\{(\d+)\}/g, (_, n) => {
      const part = m[Number(n) + 1] ?? '';
      if (p.quoted.has(n) || depth > 2) return part;
      const pt = part.trim();
      const sub = pt && /\p{L}/u.test(pt) ? (T.words.get(pt) ?? fillIn(pt, depth + 1)) : null;
      return sub == null ? part : part.replace(pt, () => sub);
    });
  }
  return null;
}

/** Make the window speak `code` ('en', or one of the languages MisterHUB has a file for). */
async function useLanguage(code) {
  if (code === T.lang) return;
  const words = new Map();
  const patterns = new Map();
  const loose = [];
  let file = null;
  if (code !== 'en') {
    try {
      file = await (await fetch(`i18n/${code}.json`)).json();
    } catch {
      return; // stays as it is
    }
    const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    for (const [en, to] of Object.entries(file.strings || {})) {
      if (!to) continue;
      if (!/\{\d+\}/.test(en)) { words.set(en, to); continue; }
      const parts = en.split(/(\{\d+\})/);
      const quoted = new Set();
      let src = '^';
      parts.forEach((part, i) => {
        const hole = /^\{(\d+)\}$/.exec(part);
        if (!hole) { src += esc(part); return; }
        if (/[“‘"']$/.test(parts[i - 1] || '')) quoted.add(hole[1]);
        src += '([\\s\\S]*?)';
      });
      const p = { re: new RegExp(`${src}$`, 'u'), to, quoted, size: en.replace(/\{\d+\}/g, '').length };
      // Filed under their first two letters, when they start with words rather than a part.
      const head = parts[0].length >= 2 ? parts[0].slice(0, 2) : null;
      if (head) { if (!patterns.has(head)) patterns.set(head, []); patterns.get(head).push(p); } else loose.push(p);
    }
    // The most particular pattern first: “{0} pages” before “{0}”.
    for (const list of [...patterns.values(), loose]) list.sort((a, b) => b.size - a.size);
  }
  Object.assign(T, { lang: code, machine: code !== 'en' && file.machine !== false, words, patterns, loose, merged: new Map() });
  document.documentElement.lang = code;
  translateStatic();
}

/** The language the config asks for, made one the window speaks. */
function wantedLanguage() {
  const want = S.doc?.language || 'system';
  const code = want === 'system' ? (S.systemLanguage || 'en') : want;
  return code === 'en' || (S.languages || []).some(([c]) => c === code) ? code : 'en';
}

/** The page's own text, from index.html, in the language in use (its English kept aside). */
function translateStatic() {
  document.querySelectorAll('header [title], header [aria-label], main [title], main [aria-label], #save').forEach((el) => {
    for (const a of ['title', 'aria-label']) {
      if (!el.hasAttribute(a)) continue;
      const key = `en${a === 'title' ? 'Title' : 'Aria'}`;
      el.dataset[key] ??= el.getAttribute(a);
      el.setAttribute(a, tr(el.dataset[key]));
    }
    if (el.id === 'save') { el.dataset.enText ??= el.textContent; el.textContent = tr(el.dataset.enText); }
  });
}

function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = v;
    else if (k === 'style' && typeof v === 'object') {
      for (const [p, x] of Object.entries(v)) {
        if (x == null) continue;
        if (p.startsWith('--')) el.style.setProperty(p, x); else el.style[p] = x;
      }
    } else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'value') el.value = v;
    else if (v === true) el.setAttribute(k, '');
    else if (k === 'title' || k === 'placeholder' || k === 'aria-label' || k === 'alt') el.setAttribute(k, v instanceof Node ? v.textContent : tr(v));
    else el.setAttribute(k, v);
  }
  const titled = T.lang === 'en' && isLabel(tag, el.className);
  for (const kid of kids.flat(Infinity)) {
    if (kid == null || kid === false) continue;
    let text = null;
    if (!(kid instanceof Node)) text = typeof kid === 'string' ? tr(kid) : String(kid);
    if (text != null && titled) text = titleCase(text);
    el.append(kid instanceof Node ? kid : document.createTextNode(text));
  }
  return el;
}

/** Labels (buttons, headings, tabs, menu items, field names, choices) are written in Title
 * Case in English; hints and messages stay sentences. */
const LABEL_TAGS = new Set(['button', 'h1', 'h2', 'h3', 'h4', 'label', 'option', 'summary', 'legend', 'th']);
const LABEL_CLASS = /(^|\s)(lib-name|lbl|p-title|cap|pp-label|gallery-group|tab)(\s|$)/;
function isLabel(tag, cls) {
  return LABEL_TAGS.has(tag) || LABEL_CLASS.test(cls || '');
}

/** Units, small after a number. */
const UNITS = new Set(['ms', 's', 'min', 'h', 'px', 'x', 'mm', 'k', 'kb', 'mb', 'gb']);
/** Short words left small inside a title, as in “Open in the Browser”. */
const SMALL_WORDS = new Set(['a', 'an', 'the', 'and', 'but', 'or', 'nor', 'for', 'so', 'yet', 'as', 'at', 'by',
  'in', 'of', 'on', 'to', 'via', 'per', 'vs', 'from', 'into', 'with']);

/**
 * `s` in Title Case: each word's first letter made capital, except short words inside it. Text
 * in quotes (a name), words with capitals or digits already (MisterHUB, F13), key combos, file
 * names and units after a number (“100 ms”) are left as they are.
 */
function titleCase(s) {
  // Quoted parts are names: kept as written.
  const parts = s.split(/(“[^”]*”|‘[^’]*’|"[^"]*")/);
  // Only the text's own first and last words are always capitalized, not those beside a quote:
  // In “media” the LEDs Show.
  return parts.map((part, i) => (i % 2 ? part : titleWords(part, i === 0, i === parts.length - 1))).join('');
}
function titleWords(s, atStart = true, atEnd = true) {
  const tokens = s.split(/(\s+)/);
  const words = tokens.map((t, i) => ({ t, i })).filter((w) => w.t.trim());
  words.forEach((w, n) => {
    const core = w.t.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, '');
    const parts = core.split('-');
    // Nothing to do, or a name (capitals inside a part: MisterHUB, iPhone), a key combo, a
    // file or an address.
    if (!parts.some((p) => /^\p{Ll}/u.test(p))) return;
    if (parts.some((p) => /^.+\p{Lu}/u.test(p)) || /[\p{N}+@_./\\:]/u.test(core)) return;
    const prev = words[n - 1]?.t;
    if (prev && /^\d[\d.,]*%?$/.test(prev) && UNITS.has(core)) return; // “100 ms”, “3 x 5”
    const next = words[n + 1]?.t;
    const last = (atEnd && n === words.length - 1) || /^[/(]/.test(next || '') || /[:/)]$/.test(w.t);
    if ((n > 0 || !atStart) && !last && !w.t.startsWith('(') && SMALL_WORDS.has(core.toLowerCase())) return;
    // Each part of a hyphenated word: “Start-Up”, “Ready-Made”.
    tokens[w.i] = w.t.replace(/(^|[^\p{L}\p{N}’'])(\p{Ll})/gu, (m, before, c) => before + c.toUpperCase());
  });
  return tokens.join('');
}

const ICONS = {
  undo: '<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>',
  redo: '<path d="m15 14 5-5-5-5"/><path d="M20 9H9.5a5.5 5.5 0 0 0 0 11H13"/>',
  pin: '<path d="M12 16v5.5"/><path d="M8 3h8l-1 7 3 3.5V16H6v-2.5L9 10z"/>',
  more: '<circle cx="5" cy="12" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="19" cy="12" r="1.3"/>',
  gear: '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  light: '<path d="M9 18h6M10 22h4"/><path d="M12 2a7 7 0 0 0-4 12.7c.6.5 1 1.3 1 2.3h6c0-1 .4-1.8 1-2.3A7 7 0 0 0 12 2z"/>',
  image: '<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-5-5L5 21"/>',
  x: '<path d="M18 6 6 18M6 6l12 12"/>',
  play: '<path d="M8 5.5v13l10.5-6.5z" fill="currentColor"/>',
  stop: '<rect x="6.5" y="6.5" width="11" height="11" rx="1.5" fill="currentColor"/>',
  pencil: '<path d="M4 20h4L18.5 9.5a2.1 2.1 0 0 0-4-4L4 16v4"/><path d="m13.5 6.5 4 4"/>',
  eye: '<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
  eyeOff: '<path d="M10.6 5.1A10 10 0 0 1 12 5c6.5 0 10 7 10 7a17 17 0 0 1-2.2 3.1M6.6 6.6C3.6 8.5 2 12 2 12s3.5 7 10 7a9.7 9.7 0 0 0 5.4-1.6"/><path d="M9.9 9.9a3 3 0 0 0 4.2 4.2"/><path d="m3 3 18 18"/>',
  trash: '<path d="M4 7h16M10 11v6M14 11v6"/><path d="M5 7l1 12a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/>',
  warn: '<path d="M12 9v4M12 17h.01"/><path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/>',
  error: '<circle cx="12" cy="12" r="9"/><path d="M12 8v4M12 16h.01"/>',
  chevron: '<path d="m6 9 6 6 6-6"/>',
  grip: '<circle cx="9" cy="6" r="1"/><circle cx="15" cy="6" r="1"/><circle cx="9" cy="12" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="9" cy="18" r="1"/><circle cx="15" cy="18" r="1"/>',
  up: '<path d="m6 15 6-6 6 6"/>',
  grid: '<rect x="4" y="4" width="7" height="7" rx="1.5"/><rect x="13" y="4" width="7" height="7" rx="1.5"/><rect x="4" y="13" width="7" height="7" rx="1.5"/><rect x="13" y="13" width="7" height="7" rx="1.5"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>',
  link: '<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>',
  turn: '<path d="M20 12a8 8 0 1 1-2.6-5.9"/><path d="M20 3v5h-5"/>',
  turnBack: '<path d="M4 12a8 8 0 1 0 2.6-5.9"/><path d="M4 3v5h5"/>',
  press: '<circle cx="12" cy="12" r="8"/><circle cx="12" cy="12" r="3"/>',
  key: '<rect x="2" y="6" width="20" height="12" rx="2"/><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7 14h10"/>',
};
function icon(name) {
  const t = document.createElement('template');
  t.innerHTML = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name]}</svg>`;
  return t.content.firstChild;
}

/* ------------------------------------------------------------------ keyboard */

/*
 * Parts of the page are drawn again after most changes, which takes away the very control the
 * keyboard was on. keepFocus() puts it back on the same control in the new drawing.
 */
const FOCUSABLE = 'button, input, select, textarea, summary, [tabindex]';
const reachable = (root) => [...root.querySelectorAll(FOCUSABLE)].filter((el) => !el.disabled && el.getClientRects().length);

/** What tells a control from the others: its place on the hub, or its name and where it is. */
function controlId(el) {
  for (const k of ['key', 'ctl', 'fader', 'strip', 'foot']) if (el.dataset[k] !== undefined) return `${k} ${el.dataset[k]}`;
  if (el.closest('#profiles')) return el.className; // its text is the profile's name
  const named = el.matches('button, summary, [role=button]') ? el.textContent : '';
  return [el.tagName, el.type || '', el.getAttribute('aria-label') || named,
    el.closest('.field')?.querySelector('label')?.textContent || '', el.closest('.section')?.querySelector('h3')?.textContent || ''].join('|');
}

/** The control the keyboard was put back on, until the person does something with it. */
let putBack = null;
/** 1 or -1 while Tab or Shift+Tab is leaving a control: a change may be saved on the way out. */
let tabbing = 0;
/** The field Tab is leaving with a change to save: nothing has the keyboard while that happens. */
let leaving = null;
window.addEventListener('change', (e) => { if (tabbing) leaving = e.target; }, true);
window.addEventListener('keydown', (e) => {
  putBack = null;
  // Taken, or given up: what a field shows then is its own doing.
  if (e.key === 'Enter' || e.key === 'Escape') typedIn = null;
  tabbing = e.key === 'Tab' ? (e.shiftKey ? -1 : 1) : 0;
  if (tabbing) setTimeout(() => { tabbing = 0; leaving = null; });
}, true);
window.addEventListener('pointerdown', () => { putBack = null; }, true);
/** The field with something typed in it that hasn't been taken yet. */
let typedIn = null;
window.addEventListener('input', (e) => { typedIn = e.target.matches?.('input:not([type=checkbox], [type=radio], [type=range], [type=color]), textarea') ? e.target : null; }, true);
window.addEventListener('change', () => { typedIn = null; }, true);

/** Put what was typed in `from` in `to`, drawn in its place by something else than the typing. */
function keepTyped(from, to) {
  if (typedIn !== from || from.type !== to.type) return;
  typedIn = to;
  if (to.value === from.value) return;
  to.value = from.value;
  if (from.selectionStart !== null) to.setSelectionRange(from.selectionStart, from.selectionEnd);
  // The browser only says it changed when it was typed there.
  to.addEventListener('blur', () => { if (typedIn === to) to.dispatchEvent(new Event('change', { bubbles: true })); }, { once: true });
}

/** Draw `root` again with `draw`, keeping the keyboard on the control it's on. */
function keepFocus(root, draw) {
  const el = leaving || document.activeElement;
  if (!el || el === root || !root.contains(el)) { draw(); return; }
  const id = controlId(el);
  const before = reachable(root);
  const at = before.indexOf(el);
  const nth = before.filter((x) => controlId(x) === id).indexOf(el);
  const look = `${el.tagName} ${el.classList[0]}`;
  draw();
  if (el.isConnected) return;
  const after = reachable(root);
  const same = after.filter((x) => controlId(x) === id);
  let to = same[Math.min(nth, same.length - 1)];
  // Its name changed (Hide became Show), or it's gone: then stay close by.
  if (!to && after[at] && `${after[at].tagName} ${after[at].classList[0]}` === look) to = after[at];
  if (to && tabbing && el.matches('input, textarea')) {
    const all = reachable(document).filter((x) => x.tabIndex >= 0);
    const next = all[all.indexOf(to) + tabbing];
    if (next) { leaving = null; next.focus(); return; }
  }
  if (!to) { root.tabIndex = -1; to = root; }
  const typing = typedIn === el && same.includes(to);
  if (typing) keepTyped(el, to);
  to.focus({ preventScroll: true });
  if (!typing) putBack = to;
}

/** Remember where the keyboard is; what's returned puts it back there, even if that part of
 * the page has been drawn again since. */
function focusBack() {
  const el = document.activeElement;
  if (!el || el === document.body) return () => {};
  const root = el.closest('#profiles, #stage, #side-tabs, #panel, #library');
  const id = root && controlId(el);
  return () => {
    const to = el.isConnected ? el : root && (reachable(root).find((x) => controlId(x) === id) || root);
    if (to === root && root) root.tabIndex = -1;
    to?.focus({ preventScroll: true });
  };
}

/** While a dialog or the tour is up, the page behind it is out of reach. */
function behind(inert) { document.querySelectorAll('.top, #banner, .main').forEach((el) => { el.inert = inert; }); }

/** Tab goes to a set of choices or tabs as one stop, on the one that's picked. */
function oneStop(group) {
  const items = [...group.querySelectorAll('[role=radio], [role=tab]')];
  const on = items.find((el) => el.getAttribute('aria-checked') === 'true' || el.getAttribute('aria-selected') === 'true') || items[0];
  items.forEach((el) => { el.tabIndex = el === on ? 0 : -1; });
  return group;
}
// The arrow keys, Home and End move within a menu, a set of choices or a row of tabs.
document.addEventListener('keydown', (e) => {
  if (S.recording || e.ctrlKey || e.altKey || e.shiftKey || e.metaKey) return;
  const item = e.target.closest?.('[role=radio], [role=tab], [role=menuitem]');
  const group = item?.closest('[role=radiogroup], [role=tablist], [role=menu]');
  if (!group) return;
  const items = [...group.querySelectorAll(`[role=${item.getAttribute('role')}]`)];
  const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key];
  const to = step ? items[(items.indexOf(item) + step + items.length) % items.length]
    : e.key === 'Home' ? items[0] : e.key === 'End' ? items[items.length - 1] : null;
  if (!to) return;
  e.preventDefault();
  if (item.getAttribute('role') !== 'menuitem') items.forEach((el) => { el.tabIndex = el === to ? 0 : -1; });
  to.focus();
  // Colors are only moved between: Space or Enter picks one.
  if (to !== item && group.matches('.seg, [role=tablist]')) to.click();
});

/** For a part of the picture of the hub that isn't a button: the keyboard works it like one. */
const asButton = (name, on) => ({
  role: 'button', tabindex: '0', title: name, 'aria-label': name, 'aria-pressed': String(!!on),
  onkeydown: (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); e.currentTarget.click(); } },
});

/* ------------------------------------------------------------------ state */

/** How the hub sits, from the config: 'horizontal' (lying flat) or 'vertical' (standing up).
 * The base's tilt sensor can't be trusted to tell, so it's the user's choice; MisterHUB turns
 * the key and dial pictures to read upright to match. */
const orientation = () => (S.doc?.orientation === 'vertical' ? 'vertical' : 'horizontal');

/** Following the computer's own choice, as its system is called. */
const likeSystem = () => (S.os === 'windows' ? 'Like Windows' : S.os === 'macos' ? 'Like macOS' : 'Like the system');

/** The Settings window's colors, from the config: 'system' (like the computer), 'light' or 'dark'. */
const theme = () => (['light', 'dark'].includes(S.doc?.theme) ? S.doc.theme : 'system');

/** Have the window take the theme the config asks for (after a change, an undo or a reload).
 * The page's colors follow from it, through prefers-color-scheme. */
function syncTheme() {
  if (!S.doc || S.theme === theme()) return;
  S.theme = theme();
  MH.call('theme', { theme: S.theme }).catch(() => {});
}

/** Have the window speak the language the config asks for (after a change, an undo or a
 * reload). True when it changed. */
async function syncLanguage() {
  const want = wantedLanguage();
  if (want === T.lang || want === S.langAsked) return false;
  S.langAsked = want;
  await useLanguage(want);
  return T.lang === want;
}

const S = {
  doc: null,
  path: '',
  version: '',
  p: 0,                    // profile being edited
  sel: { t: 'none' },      // what the panel shows
  side: 'list',            // beside the hub: 'edit' (the selected control's settings) or 'list' (the actions)
  lib: { q: '', shut: new Set(), tab: 'actions', edit: false }, // the action list: its tab, what's searched for, which groups are folded, whether it's being edited
  dragAction: null,        // the action being dragged from the list
  moreOpen: false,         // "More options" is open in the panel
  saved: '',               // finalDoc() as last saved or loaded
  undo: [], redo: [], lastTag: null, lastTime: 0,
  devices: null,           // [{kind, name, serial, slot}], null until known
  turnMode: {},            // panel choice "same"/"split" per control, before it has actions
  lightScope: 'all', lightModule: 'all',
  recording: null,
  /** The macro recorder, while it listens. */
  macroRec: null,
  live: null,              // the latest readings, from the settings window (null until read)
  turned: {},              // how far 'dial', 'knob:left'… were turned since the window opened, in degrees
  held: new Set(),         // keys held down on the hub now
  down: new Set(),         // 'dial', 'knob:left'… pushed down on the hub now
  clip: null,              // a key copied here (without its place), to paste on another
  drag: null,              // the key being dragged on the board: { i, page, profile }
};

const P = () => S.doc.profiles[S.p];
const clone = (o) => JSON.parse(JSON.stringify(o));

function setOrDel(o, k, v) {
  if (v === undefined || v === null || v === '' || (typeof v === 'number' && Number.isNaN(v))) delete o[k];
  else o[k] = v;
}

/** Drop empty strings, objects and arrays, the way the file should look. */
function prune(v) {
  if (Array.isArray(v)) {
    const a = v.map(prune).filter((x) => x !== undefined);
    return a.length ? a : undefined;
  }
  if (v && typeof v === 'object') {
    const o = {};
    for (const [k, x] of Object.entries(v)) {
      const y = prune(x);
      if (y !== undefined) o[k] = y;
    }
      // What Home Assistant is sent goes as it was typed: an empty text means something there.
    const sent = v.home_assistant?.data;
    if (o.home_assistant && sent && Object.keys(sent).length) o.home_assistant.data = clone(sent);
    return Object.keys(o).length ? o : undefined;
  }
  if (v === '' || v === null || v === undefined || (typeof v === 'number' && Number.isNaN(v))) return undefined;
  return v;
}

/** Sections that say something by being there, with nothing in them too. */
const SAY_SO = ['obs', 'streamlabs', 'screensaver'];

function finalDoc() {
  const d = prune(clone(S.doc)) || {};
  for (const k of SAY_SO) if (S.doc[k] && typeof S.doc[k] === 'object') d[k] ||= {};
  for (const p of d.profiles || []) {
    const own = S.doc.profiles.find((q) => q.name === p.name);
    const base = baseOf(own);
    // An empty key stays only where it keeps a base's key off.
    const tidy = (keys, n) => (keys || []).filter((k) => keyHas(k) || (base && keyHas(keyOf(base, k.key, n))));
    if (own?.pages?.length) {
      // Every page stays, a blank one too, in its place.
      p.pages = own.pages.map((pg, n) => {
        const out = prune(clone(pg)) || {};
        out.keys = tidy(out.keys, n);
        if (!out.keys.length) delete out.keys;
        return out;
      });
      delete p.keys;
    } else if (p.keys) {
      p.keys = tidy(p.keys, 0);
      if (!p.keys.length) delete p.keys;
    }
    // An empty menu, too, stays where it keeps a base's off the dial.
    if (own?.dial?.menu && !own.dial.menu.length && base && partOf(base, 'dial')?.menu?.length) (p.dial ||= {}).menu = [];
    // So does having no more jobs.
    if (own?.dial?.jobs && !own.dial.jobs.length && base && partOf(base, 'dial')?.jobs?.length) (p.dial ||= {}).jobs = [];
    for (const [pos, k] of Object.entries(own?.knobs || {})) {
      if (k.jobs && !k.jobs.length && base && partOf(base, 'knobs')?.[pos]?.jobs?.length) ((p.knobs ||= {})[pos] ||= {}).jobs = [];
    }
  }
  return d;
}

const dirty = () => S.doc && JSON.stringify(finalDoc()) !== S.saved;

/** Change the config. `tag` merges quick edits to one field into one undo step. */
function commit(fn, { panel = false, tag = null } = {}) {
  const now = Date.now();
  if (!(tag && tag === S.lastTag && now - S.lastTime < 1500)) {
    S.undo.push(JSON.stringify(S.doc));
    if (S.undo.length > 200) S.undo.shift();
    S.redo = [];
  }
  S.lastTag = tag;
  S.lastTime = now;
  fn(S.doc);
  ownPluginIds();
  renderStage();
  if (panel) renderPanel(); else document.querySelectorAll('#panel img.pic').forEach(showPic);
  autosave();
  renderTop();
}

/** Each use of a plugin's action in a profile keeps its settings under an id of its own: a copy
 * of one gets a new id, and the same settings to start with. */
function ownPluginIds() {
  const pairs = [];
  for (const p of S.doc.profiles || []) {
    const seen = new Set();
    walk(p, (o) => {
      if (!o.plugin?.id) return;
      if (seen.has(o.plugin.id)) pairs.push(newPluginId(o.plugin));
      seen.add(o.plugin.id);
    });
  }
  copyPluginSettings(pairs);
}
/** Give this use of a plugin's action a new id: [the old one, the new one]. */
function newPluginId(pa) {
  const from = pa.id;
  pa.id = newId();
  return [from, pa.id];
}
function copyPluginSettings(pairs) {
  if (pairs.length) MH.call('copyPluginSettings', { pairs }).catch((e) => toast(e.message));
}
/** `x` (a copy) with new ids for the plugin actions in it, which keep their settings. */
function freshPlugins(x) {
  const pairs = [];
  walk(x, (o) => { if (o.plugin?.id) pairs.push(newPluginId(o.plugin)); });
  copyPluginSettings(pairs);
  return x;
}

/* Auto-save: a moment after the last change the config is saved, so the hub follows along
   as you edit. Quick changes in a row (typing, dragging a slider) become one save. */
const AUTOSAVE_MS = 700;

function autosave() {
  clearTimeout(S.autoTimer);
  S.autoTimer = setTimeout(autosaveNow, AUTOSAVE_MS);
}

/** Save a change still waiting to be: a saved password or token only goes to a saved address. */
async function saveWaiting() {
  if (S.autoTimer) { clearTimeout(S.autoTimer); await autosaveNow(); }
}

async function autosaveNow() {
  S.autoTimer = null;
  if (!dirty()) { renderTop(); return; }
  // A question is on screen (a shortcut being recorded, or the file changed): ask again later.
  if (!$('#modal').hidden || S.recording) { autosave(); return; }
  if (S.saving) { S.saveAgain = true; return; }
  S.saving = true;
  try {
    await save(false, true);
  } finally {
    S.saving = false;
  }
  if (S.saveAgain) { S.saveAgain = false; autosave(); }
}

function undo(back = true) {
  const from = back ? S.undo : S.redo;
  const to = back ? S.redo : S.undo;
  if (!S.doc || !from.length) return;
  to.push(JSON.stringify(S.doc));
  S.doc = JSON.parse(from.pop());
  S.p = Math.min(S.p, S.doc.profiles.length - 1);
  S.lastTag = null;
  renderAll();
  autosave();
}

/* ------------------------------------------------------------------ config knowledge */

const EFFECTS = [
  ['off', 'Off'], ['static', 'Static'], ['breathing', 'Breathing'], ['strobe', 'Strobe'], ['spring', 'Spring'],
  ['cycling', 'Cycling'], ['random', 'Random'], ['wave', 'Wave'], ['water', 'Water'], ['rainbow', 'Rainbow'],
];
const COLOR_EFFECTS = ['static', 'breathing', 'strobe', 'spring'];
const MEDIA = [
  ['play_pause', 'Play / pause'], ['next', 'Next track'], ['previous', 'Previous track'], ['stop', 'Stop'],
  ['mute', 'Mute'], ['volume_up', 'Volume up'], ['volume_down', 'Volume down'],
];
/** What a `lights` action can do to the lights switch. */
const LIGHT_SWITCH_ACTIONS = [['toggle', 'Lights off, or back on'], ['cycle', 'Lights on, dim, off'], ['on', 'Lights on'], ['dim', 'Lights dim'], ['off', 'Lights off']];
/** The lights switch's positions. */
const LIGHT_SWITCH = [['on', 'On'], ['dim', 'Dim'], ['off', 'Off']];

const ACTIONS = [
  ['', 'Nothing'], ['keys', 'Keyboard shortcut'], ['hold_keys', 'Keys held down'], ['text', 'Type text'], ['media', 'Media key'],
  ['volume', 'Change volume'], ['scroll', 'Scroll'], ['run', 'Open a program'], ['profile', 'Switch profile'], ['last_profile', 'Back to the last profile'], ['page', 'Turn the page'], ['pin', 'Stay on this profile'],
  ['app_volume', 'App volume'], ['mic', 'Microphone'], ['output', 'Playback device'], ['input', 'Recording device'],
  ['brightness', 'Monitor brightness'], ['monitor_input', 'Monitor input'], ['hub_brightness', 'Hub screen brightness'], ['game_keys', 'Game hotkey'], ['app_keys', 'Shortcut in another app'],
  ['seek', 'Seek in media'], ['timer', 'Timer'], ['stopwatch', 'Stopwatch'], ['lights', 'Lights switch'], ['lighting', 'Change the lighting'],
  ['sound', 'Play a sound'], ['close', 'Close an app'],
  ['obs', 'OBS Studio'], ['streamlabs', 'Streamlabs Desktop'], ['twitch', 'Twitch'], ['discord', 'Discord'], ['home_assistant', 'Home Assistant'], ['midi', 'MIDI'],
  ['claude', 'Claude Code'], ['plugin', 'Plugin action'],
  ['macro', 'Several steps'], ['by_app', 'Depends on the app'],
];
/** A monitor's inputs, as the config and people call them. */
const MONITOR_INPUTS = [['dp1', 'DisplayPort 1'], ['dp2', 'DisplayPort 2'], ['hdmi1', 'HDMI 1'], ['hdmi2', 'HDMI 2'], ['usbc', 'USB-C'],
  ['dvi1', 'DVI 1'], ['dvi2', 'DVI 2'], ['vga1', 'VGA 1'], ['vga2', 'VGA 2']];
const inputName = (v) => MONITOR_INPUTS.find(([k]) => k === String(v).toLowerCase())?.[1] || `Input ${v}`;
/** One thing or a list of them, as a list. */
const listOf = (v) => (Array.isArray(v) ? v : v === undefined || v === '' ? [] : [v]);
/** The apps an action or fader is for, as they're typed, and back: one, or a list. */
const appsText = (v) => listOf(v).join(', ');
function appsOf(text) {
  const all = text.split(',').map((s) => s.trim()).filter(Boolean);
  return all.length > 1 ? all : all[0] || '';
}
const PIN_TO = [['toggle', 'Switch'], ['on', 'Stay'], ['off', 'Follow apps again']];
/** What pressing a sound's key again does while it plays. */
const SOUND_AGAIN = [['stop', 'Stops it'], ['restart', 'Starts it over'], ['overlap', 'Plays it on top']];
/** How long a sound may take to fade in or out, in seconds. */
const FADES = [0, 1, 2, 3, 5, 10];
/** What an OBS action can do. */
const OBS_DO = [
  ['record', 'Start or stop recording'], ['stream', 'Start or stop streaming'], ['pause', 'Pause or resume recording'],
  ['replay', 'Save the replay buffer'], ['virtualcam', 'Start or stop the virtual camera'],
  ['scene', 'Switch scene'], ['mute', 'Mute or unmute a source'], ['source', 'Show or hide a source'],
  ['filter', 'Turn a filter on or off'], ['transition_to', 'Choose the transition'], ['replay_buffer', 'Start or stop the replay buffer'],
  ['studio_mode', 'Studio mode on or off'], ['preview', 'Studio mode: preview a scene'], ['transition', 'Studio mode: put the preview on air'],
];
/** Which of those an action is, and what each starts out as. */
function obsKind(v) {
  if (typeof v !== 'object') return v;
  return ['filter', 'source', 'scene', 'mute', 'preview'].find((k) => v[k] !== undefined) || 'transition_to';
}
const OBS_NEW = {
  scene: { scene: '' }, mute: { mute: '' }, source: { source: '' }, filter: { filter: '', source: '' },
  transition_to: { transition: '' }, preview: { preview: '' },
};
/** What a Streamlabs Desktop action can do: as OBS, but for what Streamlabs lets others do. */
const SL_DO = OBS_DO.filter(([k]) => ['record', 'stream', 'replay', 'scene', 'mute', 'source', 'replay_buffer', 'studio_mode', 'transition'].includes(k));
/** What a Twitch action can do, a Discord one, and what those that need more start out as. */
const TWITCH_DO = [
  ['clip', 'Make a clip'], ['marker', 'Mark this moment'], ['say', 'Say something in your chat'], ['title', 'Change the stream’s title'],
  ['ad', 'Play an ad'], ['snooze_ad', 'Put off the next ad'], ['slow_chat', 'Slow chat on or off'], ['followers_only', 'Followers-only chat on or off'],
  ['subscribers_only', 'Subscribers-only chat on or off'], ['emotes_only', 'Emotes-only chat on or off'], ['shield', 'Shield mode on or off'], ['clear_chat', 'Clear the chat'],
];
const TWITCH_NEW = { say: { say: '' }, title: { title: '' }, ad: { ad: 60 } };
const twitchKind = (v) => (typeof v === 'object' ? Object.keys(v)[0] : v);
const DISCORD_DO = [
  ['mute', 'Mute or unmute'], ['deafen', 'Deafen or hear again'], ['join', 'Join or leave a voice channel'], ['leave', 'Leave the voice channel'],
  ['push_to_talk', 'Push to talk on or off'], ['noise_suppression', 'Noise suppression on or off'],
];
/** The programs and services a key can show the state of, as the config and people call them. */
const FOLLOWED = { obs: 'OBS', streamlabs: 'Streamlabs Desktop', twitch: 'Twitch', discord: 'Discord' };
/** What a key does with a Claude Code session. */
const CLAUDE_DO = [['open', 'Go to the session'], ['allow', 'Allow what it asks'], ['deny', 'Deny what it asks']];
/** What a key for `session` is called while there's no such session, as service.rs has it. */
function claudeName(session) {
  if (typeof session === 'number') return `Claude ${session}`;
  return String(session || '').trim().replace(/[\\/]+$/, '').split(/[\\/]/).pop() || 'Claude';
}
/** What those do that is over at once: there is nothing to show as on. */
const AT_ONCE = ['replay', 'transition', 'clip', 'marker', 'say', 'title', 'ad', 'snooze_ad', 'clear_chat', 'leave'];
/** Home Assistant services most keys want. */
const HA_SERVICES = ['light.toggle', 'light.turn_on', 'light.turn_off', 'switch.toggle', 'scene.turn_on', 'script.turn_on',
  'input_boolean.toggle', 'fan.toggle', 'cover.toggle', 'media_player.media_play_pause', 'media_player.volume_up', 'media_player.volume_down'];
/** Live readings a key or the dial can show, with made-up values for the picture of the hub. */
const LIVE = [
  ['clock', 'Clock', '12:34', 'Tue 16'], ['volume', 'Volume', '42%', 'VOL'], ['app_volume', 'Volume of the app in front', '65%', 'App'],
  ['cpu', 'CPU', '23%', 'CPU'], ['ram', 'Memory', '61%', 'RAM'], ['gpu', 'GPU', '8%', 'GPU'], ['now_playing', 'Now playing', '♫', 'Playing'],
  ['mic', 'Microphone', '80%', 'MIC'], ['timer', 'Timer', '25:00', 'TIMER'], ['weather', 'Weather', '12\u00b0', 'Cloudy'],
  ['cpu_temp', 'CPU temperature', '54\u00b0', 'CPU TEMP'], ['gpu_temp', 'GPU temperature', '48\u00b0', 'GPU TEMP'],
  ['net_down', 'Download speed', '12.4', '\u2193 MB/s'], ['net_up', 'Upload speed', '860', '\u2191 KB/s'], ['disk', 'Disk', '12%', 'DISK'],
  ['battery', 'Battery', '82%', 'BATTERY'], ['stopwatch', 'Stopwatch', '1:23', 'STOPWATCH'],
  ['claude', 'Claude Code session', 'Working', 'Claude'], ['home', 'Home Assistant', '21.5\u00b0', 'Living room'],
];
/** Readings that need a key to say what of: they aren't for the dial. */
const KEYS_ONLY = ['home'];
/** What names a live key: for a Claude Code session, which one it is. */
const liveLabel = (k) => (k?.show === 'claude' ? claudeName(k.session) : k?.label);
/** What a live key is of: a clock's time zone, or something of Home Assistant's. */
const liveOfWhat = (k) => (k?.show === 'home' ? k.entity : k?.zone);
/** Readings with a history, which a key can show as a line. */
const LOADS = ['cpu', 'ram', 'gpu', 'disk'];
/** A made-up history, for pictures of keys that aren't on the hub. */
const MADE_UP = [8, 10, 9, 14, 22, 19, 30, 41, 36, 48, 55, 47, 38, 41, 30, 24, 28, 19, 15, 12, 14, 9];
const liveOf = (name) => LIVE.find(([n]) => typeof name === 'string' && n === name.trim().toLowerCase());
/** Readings that fill a ring on the dial. */
const LEVELS = new Set(['volume', 'app_volume', 'cpu', 'ram', 'gpu', 'mic', 'timer', 'cpu_temp', 'gpu_temp', 'disk', 'battery']);

/** What a live reading might show, for a picture of a key that isn't on the hub. */
function madeUp(name, dial) {
  const [, , value, caption] = liveOf(name);
  const level = /[%\u00b0]$/.test(value) && name !== 'weather' && name !== 'home' ? parseInt(value, 10) : null;
  return {
    value: dial && value.endsWith('%') ? String(level) : value, caption: dial && name === 'volume' ? 'VOLUME' : caption, level, dim: false,
    ...(LOADS.includes(name) ? { was: MADE_UP } : {}), ...(name === 'weather' ? { code: 2 } : {}), ...(name === 'now_playing' ? { playing: true } : {}),
    ...(name === 'claude' ? { state: 'working' } : {}),
  };
}

/**
 * What a live reading shows now, on a key or (`dial`) the round screen: { value, caption,
 * level, dim }. Real once the settings window has read it, made up until then. A timer at rest
 * says the minutes a press `starts`.
 */
function liveNow(name, dial, zone, label, starts) {
  // A clock in another time zone, named by the key's label.
  if (name === 'clock' && zone) {
    const z = S.extra?.zones?.[zone];
    const named = (label || '').split('\n')[0];
    if (!z) return { value: '12:34', caption: named || zone.replace(/ Standard Time$/, ''), level: null, dim: !S.extra };
    return { value: z.time, caption: named || (dial ? z.dial : z.key), level: null, dim: false };
  }
  // As it was when Home Assistant was last asked, from here.
  if (name === 'home') {
    loadHaEntities(false, true);
    const e = (S.haEntities || []).find((x) => x.id === zone);
    return e ? { value: tr(e.value), caption: label || e.name, level: e.level, dim: false } : { value: '\u2013', caption: label || 'Home Assistant', level: null, dim: true };
  }
  // What the sessions are doing is only on the hub: here it's the key at rest.
  if (name === 'claude') return { value: 'Ready', caption: label || 'Claude', level: null, dim: false, state: 'idle' };
  const deg = (v, caption) => (v == null ? { value: '\u2013', caption, level: null, dim: true } : { value: `${v}\u00b0`, caption, level: Math.max(0, Math.min(100, v)), dim: false });
  if (S.extra && name === 'cpu_temp') return deg(S.extra.temps?.cpu, 'CPU TEMP');
  if (S.extra && name === 'gpu_temp') return deg(S.extra.temps?.gpu, 'GPU TEMP');
  if (S.extra && name === 'weather') {
    const w = S.extra.weather;
    if (!S.doc?.weather?.place) return { value: '\u2013', caption: 'No place set', level: null, dim: true };
    return w ? { value: `${w.temp}\u00b0`, caption: w.sky, level: null, dim: false, code: w.code, night: w.night } : { value: '\u2013', caption: 'WEATHER', level: null, dim: true };
  }
  const L = S.live;
  if (!L) return madeUp(name, dial);
  const none = (caption) => ({ value: '–', caption, level: null, dim: true });
  const pct = (v, caption) => (v == null ? none(caption) : { value: dial ? String(v) : `${v}%`, caption, level: v, dim: false });
  const vol = (r, caption) => (r ? { ...pct(r.level, r.muted ? 'MUTED' : caption), dim: r.muted } : none(caption));
  switch (name) {
    case 'clock': return { value: L.clock.time, caption: dial ? L.clock.dial : L.clock.key, level: null, dim: false };
    case 'volume': return vol(L.volume, dial ? 'VOLUME' : 'VOL');
    case 'app_volume': return vol(L.app_volume.reading, L.app_volume.app || 'App');
    case 'mic': return L.mic ? { ...pct(L.mic.level, L.mic.muted ? 'MIC OFF' : 'MIC'), dim: L.mic.muted } : none('MIC');
    case 'now_playing': {
      const m = L.now_playing;
      if (!m) return none('Nothing playing');
      return {
        value: m.playing ? '▶' : '❚❚', caption: m.title || m.artist || 'Playing', level: null, dim: !m.playing, playing: !!m.playing,
        cover: m.cover != null ? `/cover?t=${m.cover}` : null,
      };
    }
    case 'net_down':
    case 'net_up': {
      const way = name === 'net_down' ? '\u2193' : '\u2191';
      return L[name] ? { value: L[name][0], caption: `${way} ${L[name][1]}`, level: null, dim: false } : none(`${way} KB/s`);
    }
    case 'battery': return L.battery ? pct(L.battery.level, L.battery.charging ? 'CHARGING' : 'BATTERY') : none('NO BATTERY');
    case 'timer': return starts
      ? { value: starts < 60 ? `${starts}:00` : `${Math.floor(starts / 60)}:${String(starts % 60).padStart(2, '0')}:00`, caption: 'TIMER', level: 100, dim: true }
      : none('TIMER');
    case 'stopwatch': return { value: '0:00', caption: 'STOPWATCH', level: null, dim: true };
    default: return { ...pct(L[name], name.toUpperCase()), was: L.was?.[name] };
  }
}

/** The minutes a timer action starts, if it does. */
const minutesOf = (a) => (Number(a?.timer) > 0 ? Number(a.timer) : null);

/** A key's face for a live reading. */
function liveKeyKids(name, zone, label, starts) {
  const v = liveNow(name, false, zone, label, starts);
  if (v.cover) return [h('img', { class: 'cover', src: v.cover, alt: v.caption })];
  return [h('b', null, v.value), h('small', null, v.caption)];
}

/** The round screen for a live reading. */
function liveDialKids(name, zone, starts) {
  const v = liveNow(name, true, zone, null, starts);
  if (v.cover) return [h('img', { class: 'cover', src: v.cover, alt: v.caption })];
  return [LEVELS.has(name) ? h('div', { class: `vol-arc${v.dim ? ' dim' : ''}`, style: { '--lvl': v.level ?? 0 } }) : null,
    h('div', { class: `vol${v.dim ? ' dim' : ''}` }, v.value, h('small', null, v.caption))];
}

/** Something is half-done here (typing, a question, a shortcut being recorded): don't redraw. */
function busy() {
  const f = document.activeElement;
  // A control the keyboard was only put back on isn't being used yet.
  return !$('#modal').hidden || S.recording
    || (f && f !== document.body && f !== putBack && f.matches('input:not([type=checkbox]):not([type=radio]):not([type=range]), textarea, select, [contenteditable]'));
}

/** Show the profile the hub went over to, when the person isn't in the middle of something. */
function followHub() {
  if (!S.doc || busy()) return;
  if (S.panelDue) { S.panelDue = false; renderPanel(); }
  // The page first: what's being typed belongs to the key on the page that's open.
  const turned = S.hubPage;
  S.hubPage = null;
  if (turned) (S.pageOf ||= {})[turned.profile] = turned.page;
  const i = S.hubProfile ? S.doc.profiles.findIndex((p) => p.name === S.hubProfile) : -1;
  S.hubProfile = null;
  if (i >= 0 && i !== S.p) { S.p = i; renderAll(); } else if (turned && P()?.name === turned.profile) renderAll();
}

/** Draw the panel again for an answer that came by itself: not under a plugin's own settings
 * page while that's being used, which would start over. */
function panelLater() {
  if (document.activeElement?.tagName === 'IFRAME') S.panelDue = true; else renderPanel();
}

/**
 * The hub shows the profile picked here. One it doesn't know yet (just added or imported) is
 * asked for again once it's saved; see save().
 */
function showPicked() {
  const name = P()?.name;
  const page = curPage();
  S.wantOnHub = name;
  if (name && (name !== S.onHub || page !== (S.onHubPage || 0))) MH.call('showOnHub', { profile: name, page }).catch(() => {});
}

/** Put the latest readings on the picture of the hub, without drawing it all again. */
function refreshLive() {
  document.querySelectorAll('[data-live]').forEach((el) => {
    const { live, zone, label } = el.dataset;
    const starts = Number(el.dataset.starts);
    el.classList.toggle('dim', liveNow(live, false, zone, label, starts).dim);
    el.replaceChildren(...liveKeyKids(live, zone, label, starts));
  });
  document.querySelectorAll('[data-live-dial]').forEach((el) => el.replaceChildren(...liveDialKids(el.dataset.liveDial, el.dataset.zone, Number(el.dataset.starts)).filter(Boolean)));
  document.querySelectorAll('img.pic').forEach(showPic);
}

/* ------------------------------------------------------------------ the hub's own pictures */

/*
 * Keys and the dial look here as they do on the hub because MisterHUB draws both (pictures.rs).
 * The page asks for the pictures it shows many at a time, and keeps them by what it asked. A
 * picture lies over the page's own drawing of the same key, which is what's seen until the first
 * one comes and where there can't be one: a color half typed, a file that's gone.
 */
const PICS = { kept: new Map(), want: new Map(), slots: new Map(), busy: false, most: 900 };
const STILL = window.matchMedia('(prefers-reduced-motion: reduce)');
/** What of a key says how it looks. */
const DRAWN = ['label', 'color', 'text_color', 'icon_color', 'icon', 'app_icon', 'image', 'image_fit', 'display', 'label_position', 'label_size', 'show', 'zone', 'gauge'];
const only = (o, fields) => Object.fromEntries(fields.filter((f) => o?.[f] != null && o[f] !== '').map((f) => [f, o[f]]));

/** How many times its size on the hub (`hub` pixels) a picture is asked for, to be `css` wide here. */
function picScale(css, hub) {
  const need = (css * (window.devicePixelRatio || 1)) / hub;
  return [0.5, 1, 1.5, 2].find((s) => s >= need * 0.95) || 3;
}

/** `v`, from liveNow() or madeUp(), as pictures.rs takes it. */
function reading(name, v, gauge) {
  return {
    kind: name, value: String(v.value), caption: String(v.caption ?? ''), level: v.level == null ? null : Math.round(v.level), dim: !!v.dim,
    ...(gauge === 'graph' && v.was ? { was: v.was } : {}),
    ...(v.code == null ? {} : { code: v.code, night: !!v.night }), ...(v.state ? { state: v.state } : {}),
    ...(v.playing === undefined ? {} : { playing: v.playing, cover: !!v.cover }),
  };
}

/**
 * What to ask for a picture of key `k` on keypad `pad`: with the readings of now, or made-up
 * ones (`sample`); at place `at` with its part of the key scene behind it.
 */
function keyAsk(k, pad, { css, at, sample = false }) {
  const ask = { keypad: only(pad, ['style', 'key_color', 'text_color']), key: only(k, DRAWN), scale: picScale(css, 72) };
  const live = liveOf(k?.show)?.[0];
  if (live) {
    const v = sample ? madeUp(live, false) : liveNow(live, false, liveOfWhat(k), liveLabel(k), minutesOf(k.action));
    return [{ ...ask, live: reading(live, v, k.gauge) }, v.cover];
  }
  if (at !== undefined && pad?.scene && !k?.image && !k?.color) {
    ask.keypad.scene = pad.scene;
    ask.scene_at = at;
    if (orientation() === 'vertical') ask.vertical = true;
  }
  return [ask];
}

/** The same for the dial: its menu, or a live reading. Null for a picture file or a plugin. */
function dialAsk(dial, pad, css) {
  const ask = { keypad: only(pad, ['style']), scale: picScale(css, 240) };
  if (dial.menu?.length) return [{ ...ask, menu: dial.menu.slice(0, MENU_MAX).map((m) => only(m, ['label', 'icon'])) }];
  const live = liveOf(dial.screen)?.[0];
  if (!live) return null;
  const v = liveNow(live, true, dial.zone, null, minutesOf(dial.press));
  return [{ ...ask, live: reading(live, v) }, v.cover];
}

/**
 * The picture `make` asks for, as an image to lay over what it shows. The one in a `slot` (a
 * place on the board) is the same image each time the board is drawn, so it never blinks.
 */
function pic(slot, make) {
  const el = (slot && PICS.slots.get(slot)) || h('img', { class: 'pic', alt: '', draggable: 'false', decoding: 'sync', hidden: true });
  if (slot) PICS.slots.set(slot, el);
  el.make = make;
  // Those on the board wait for its size, the first time.
  if (!slot || S.boardScale) showPic(el);
  return el;
}

/** Have `el` show what it should by now, asking for it where it isn't kept. */
function showPic(el) {
  const made = el.make();
  if (!made) { el.sig = ''; putPic(el, null); return; }
  const sig = JSON.stringify([...made, T.lang, S.doc?.font]);
  if (sig === el.sig) {
    // Moving pictures stop while they aren't on the page.
    if (el.frames?.length > 1 && !el.timer) putPic(el, el.frames);
    return;
  }
  el.sig = sig;
  const got = PICS.kept.get(sig);
  if (got !== undefined) {
    PICS.kept.delete(sig);
    PICS.kept.set(sig, got);
    putPic(el, got);
    return;
  }
  const w = PICS.want.get(sig);
  if (w) w.els.push(el); else PICS.want.set(sig, { ask: made[0], els: [el] });
  askPics();
}

function putPic(el, frames) {
  clearTimeout(el.timer);
  el.timer = 0;
  el.frames = frames;
  el.hidden = !frames;
  if (!frames) { el.removeAttribute('src'); return; }
  const show = (i) => {
    el.src = frames[i][0];
    el.timer = frames.length > 1 && !STILL.matches ? setTimeout(() => {
      el.timer = 0;
      if (el.isConnected) show((i + 1) % frames.length);
    }, Math.max(20, frames[i][1])) : 0;
  };
  show(0);
}

/** Ask for what's wanted, one lot after another: while a color is dragged, only for the latest. */
async function askPics() {
  if (PICS.busy) return;
  PICS.busy = true;
  await null; // so the rest of what's being drawn is in the first lot
  while (PICS.want.size) {
    for (const [sig, w] of PICS.want) if (!w.els.some((el) => el.sig === sig)) PICS.want.delete(sig);
    const lot = [...PICS.want].slice(0, 200);
    if (!lot.length) break;
    const got = await MH.call('pictures', { language: T.lang, font: S.doc?.font || null, ask: lot.map(([, w]) => w.ask) }).catch(() => null);
    lot.forEach(([sig, w], i) => {
      PICS.want.delete(sig);
      const frames = got?.[i] || null;
      if (got) PICS.kept.set(sig, frames);
      for (const el of w.els) if (el.sig === sig) putPic(el, frames);
    });
    for (const sig of PICS.kept.keys()) { if (PICS.kept.size <= PICS.most) break; PICS.kept.delete(sig); }
  }
  PICS.busy = false;
}

/** Ask again for the pictures made from files: one may have been changed in another program. */
window.addEventListener('focus', () => {
  const fromFile = (sig) => /"(image|scene|app_icon)":/.test(sig);
  for (const sig of [...PICS.kept.keys()]) if (fromFile(sig)) PICS.kept.delete(sig);
  document.querySelectorAll('img.pic').forEach((el) => { if (el.sig && fromFile(el.sig)) { el.sig = ''; showPic(el); } });
});

/**
 * Readings MisterHUB doesn't send twice a second (clocks elsewhere, temperatures, the
 * weather): asked for every couple of seconds, and only those the board shows.
 */
async function refreshExtra() {
  if (!S.doc || !S.live) return;
  const p = P();
  const shown = view(p).keys.filter((k) => k.show && !k.plugin).map((k) => [liveOf(k.show)?.[0], k.zone]);
  if (liveOf(p.dial?.screen) && !p.dial?.plugin) shown.push([liveOf(p.dial.screen)[0], p.dial.zone]);
  const zones = [...new Set(shown.filter(([n, z]) => n === 'clock' && z).map(([, z]) => z))];
  const wants = (n) => shown.some(([k]) => k === n);
  const extra = { ...(S.extra || {}) };
  const w = S.doc.weather;
  await Promise.all([
    zones.length ? MH.call('zoneTimes', { zones }).then((r) => { extra.zones = r; }).catch(() => {}) : null,
    wants('cpu_temp') || wants('gpu_temp') ? MH.call('temps').then((r) => { extra.temps = r; }).catch(() => {}) : null,
    wants('weather') && w?.place ? MH.call('weather', { place: w.place, fahrenheit: w.units === 'fahrenheit' }).then((r) => { extra.weather = r; }).catch(() => {}) : null,
  ]);
  S.extra = extra;
  refreshLive();
}
setInterval(refreshExtra, 2000);


/** Light up what was pressed or turned on the hub. */
/** MisterHUB is quitting: save what can be saved, and close with it. */
async function closeWithHub() {
  if (dirty() && !problems().length) await save(false, true).catch(() => {});
  MH.send('close');
}

/** How far a knob or the dial goes round at a time, in degrees. */
const NOTCH = 15;

function showInput(e) {
  if (e.t === 'quit') { closeWithHub(); return; }
  if (e.t === 'notice') {
    // Something to know about the hub, such as the base keeping the computer awake.
    if (e.text) tiltBanner(e.text);
    else setNotice('tilt', null);
    return;
  }
  if (e.t === 'why') {
    S.why = e.why;
    renderWhy();
    if (S.sel.t === 'profile' && !busy()) renderPanel();
    return;
  }
  if (e.t === 'failed') {
    // Something the hub was asked to do didn't work: say so, and on its key's panel.
    S.failed = { key: e.key, text: e.text, profile: S.onHub, page: S.onHubPage || 0 };
    toast(e.key == null ? `That didn’t work: ${e.text}` : `Key ${e.key + 1} didn’t work: ${e.text}`);
    if (S.sel.t === 'key' && S.sel.i === e.key && !busy()) renderPanel();
    return;
  }
  const flash = (el) => {
    if (!el) return;
    el.classList.remove('turned');
    void el.offsetWidth; // start the animation again
    el.classList.add('turned');
  };
  if (e.t === 'profile') {
    // The hub went over to another profile: show that one, once nothing is being typed here.
    S.hubProfile = e.name;
    S.onHub = e.name;
    // A profile comes in on its first page.
    S.onHubPage = 0;
    if (e.name !== P()?.name) (S.pageOf ||= {})[e.name] = 0;
    followHub();
    return;
  }
  if (e.t === 'lights') {
    S.lights = e.mode;
    renderStage();
    if (S.sel.t === 'lighting') renderPanel();
    return;
  }
  if (e.t === 'page') {
    // The hub turned the page: show that page here too, unless something is being typed.
    S.onHubPage = e.page;
    S.hubPage = S.onHub ? { profile: S.onHub, page: e.page } : null;
    followHub();
    return;
  }
  if (e.t === 'faders') {
    // The sliders stand where the hub says: move them on the board, and light up those moving.
    const was = S.faderAt;
    S.faderAt = e.at;
    e.at.forEach((v, i) => {
      const el = document.querySelector(`[data-fader="${i + 1}"]`);
      if (!el) return;
      el.querySelector('.track')?.style.setProperty('--down', faderDown(i));
      if (was && was[i] !== v) {
        el.classList.add('moved');
        clearTimeout(el.movedTimer);
        el.movedTimer = setTimeout(() => el.classList.remove('moved'), 400);
      }
    });
    const now = document.getElementById('fader-now');
    if (now && S.sel.t === 'fader') now.textContent = tr(`Now at ${e.at[S.sel.n - 1]} %`);
    return;
  }
  if (e.t === 'keys') {
    S.held = new Set(e.held);
    document.querySelectorAll('[data-key]').forEach((el) => el.classList.toggle('pressed', S.held.has(Number(el.dataset.key))));
    return;
  }
  const id = e.t === 'dial' ? 'dial' : `${e.t}:${e.pos || e.side}`;
  const el = document.querySelector(`[data-ctl="${id}"]`);
  if ('down' in e) {
    if (e.down) S.down.add(id); else S.down.delete(id);
    el?.classList.toggle('pressed', e.down);
  }
  if (e.turn) {
    // The knurling goes round with the real one.
    S.turned[id] = (S.turned[id] || 0) + (e.turn === 'right' ? NOTCH : e.turn === 'left' ? -NOTCH : 0);
    el?.style.setProperty('--turn', `${S.turned[id]}deg`);
    flash(el);
  }
}

/* ------------------------------------------------------------------ Stream Deck plugins */

/** The plugin and action definition for an action UUID, from the installed plugins. */
function pluginAction(uuid) {
  for (const p of S.plugins?.plugins || []) {
    const a = p.actions.find((x) => x.uuid === uuid);
    if (a) return { plugin: p, action: a };
  }
  return null;
}
const newId = () => [...crypto.getRandomValues(new Uint8Array(6))].map((b) => b.toString(16).padStart(2, '0')).join('');
const plainUrl = (u) => `url("${u}")`;

async function loadPlugins() {
  try {
    const list = await MH.call('plugins');
    const changed = JSON.stringify(list) !== JSON.stringify(S.plugins);
    S.plugins = list;
    if (changed && S.catalog) loadCatalog();
    if (changed) { renderStage(); if (['plugins', 'key', 'dial', 'knob'].includes(S.sel.t)) panelLater(); }
  } catch { /* keep the last list */ }
}

/** The plugin catalog, for its updates: without it (offline, say) there are none to show. */
async function loadCatalog() {
  try {
    const list = await MH.call('catalogList') || [];
    const changed = JSON.stringify(list) !== JSON.stringify(S.catalog);
    S.catalog = list;
    if (changed && S.sel.t === 'plugins' && !busy()) renderPanel();
  } catch { S.catalog ||= []; }
}

/** Choosing between MisterHUB's own actions and a plugin's, for a key (`keys`) or a dial or knob. */
function pluginChooser({ obj, ensure, forKeys, clear }) {
  const o = obj() || {};
  const mode = o.plugin ? 'plugin' : 'own';
  const pick = (m) => commit(() => {
    const x = ensure();
    if (m === 'own') { delete x.plugin; return; }
    const first = (S.plugins?.plugins || []).flatMap((p) => p.actions).find((a) => (forKeys ? a.keys : a.dials));
    x.plugin = { action: first?.uuid || '', id: newId() };
    clear(x);
  }, { panel: true });
  const kids = [field('Uses', seg([['own', 'MisterHUB actions'], ['plugin', 'A plugin action']], mode, pick))];
  if (mode === 'own') return kids;
  const groups = (S.plugins?.plugins || []).map((p) => [p, p.actions.filter((a) => (forKeys ? a.keys : a.dials))]).filter(([, as]) => as.length);
  if (!groups.length) {
    kids.push(hint(forKeys ? 'No installed plugin has actions for keys. Add plugins under Settings › Plugins.' : 'No installed plugin has dial actions. Add plugins under Settings › Plugins.', true));
    return kids;
  }
  const known = pluginAction(o.plugin.action);
  kids.push(field('Action', h('select', {
    'aria-label': 'Plugin action',
    onchange: (e) => commit(() => { const x = ensure(); x.plugin = { action: e.target.value, id: newId() }; }, { panel: true }),
  }, known ? null : h('option', { value: o.plugin.action, selected: true }, `${o.plugin.action || 'Choose…'} (not installed)`),
  groups.map(([p, as]) => h('optgroup', { label: p.name }, as.map((a) => h('option', { value: a.uuid, selected: a.uuid === o.plugin.action }, a.name)))))));
  if (known) {
    const { plugin, action } = known;
    if (action.tooltip) kids.push(hint(action.tooltip));
    if (!plugin.running) kids.push(hint(plugin.problem ? `${plugin.name} isn’t running: ${plugin.problem}.` : `${plugin.name} isn’t running yet.`, true));
    if (action.inspector) kids.push(inspectorFrame(o.plugin));
    else kids.push(hint('This action has no settings of its own.'));
  } else kids.push(hint('This action’s plugin isn’t installed, so the control does nothing.', true));
  return kids;
}

/** The action's own settings page, from its plugin, connected to MisterHUB. */
function inspectorFrame(pa, step = false) {
  const box = h('div', { class: 'pi-box' }, h('div', { class: 'hint' }, 'Opening its settings…'));
  MH.call('inspector', { action: pa.action, id: pa.id, step }).then((r) => {
    const args = { port: r.port, uuid: r.uuid, event: r.event, info: r.info, actionInfo: r.actionInfo };
    // Sandboxed: the plugin's page runs its scripts and forms, but can't take the window
    // elsewhere or open others.
    const frame = h('iframe', {
      class: 'pi-frame', title: 'Action settings', sandbox: 'allow-scripts allow-same-origin allow-forms',
      src: `${r.src}#${encodeURIComponent(JSON.stringify(args))}`,
    });
    box.replaceChildren(frame, hint('These settings are kept by the plugin as you change them.'));
  }, (e) => box.replaceChildren(hint(e.message, true)));
  return field('Settings', box);
}

/** The installed plugins with actions that can run as a step: [plugin, its actions]. */
const pluginSteps = () => (S.plugins?.plugins || []).map((p) => [p, p.actions.filter((a) => a.steps)]).filter(([, as]) => as.length);

/** A plugin's action run as an action: which one, the state it should go to, and its settings. */
function pluginStepEditor(pa, set) {
  const known = pluginAction(pa.action);
  const states = known?.action.states || [];
  return [
    field('Action', h('select', {
      'aria-label': 'Plugin action',
      onchange: (e) => set({ plugin: { action: e.target.value, id: newId() } }, true),
    }, known ? null : h('option', { value: pa.action, selected: true }, pa.action ? `${pa.action} (not installed)` : 'Choose…'),
    pluginSteps().map(([p, as]) => h('optgroup', { label: p.name }, as.map((a) => h('option', { value: a.uuid, selected: a.uuid === pa.action }, raw(a.name))))))),
    states.length > 1 ? field('Set it to', h('select', {
      'aria-label': 'Set it to',
      onchange: (e) => { const x = { ...pa }; setOrDel(x, 'state', e.target.value === '' ? undefined : Number(e.target.value)); set({ plugin: x }, true); },
    }, h('option', { value: '', selected: pa.state === undefined }, states.length === 2 ? 'Its other state' : 'Up to the plugin'),
    states.map((s, i) => h('option', { value: i, selected: pa.state === i }, s ? raw(s) : `State ${i + 1}`)))) : null,
    known && !known.plugin.running ? hint(known.plugin.problem ? `${known.plugin.name} isn’t running: ${known.plugin.problem}.` : `${known.plugin.name} isn’t running yet.`, true) : null,
    known?.action.inspector ? inspectorFrame(pa, true) : null,
    hint(known ? 'Presses the plugin’s action, as in a Stream Deck multi-action. It can’t draw on the key here.'
      : 'This action’s plugin isn’t installed, so it does nothing.', !known),
  ];
}
/** Inside a macro: no nested macros, a pause, and letting go of the keys a step holds down. */
const STEP_ONLY = [['wait', 'Wait'], ['let_go', 'Let go of the keys']];
const STEP_ACTIONS = [...ACTIONS.filter(([t]) => !['macro', 'by_app'].includes(t)), ...STEP_ONLY];
/** For one app's action inside a 'Depends on the app'. */
const INNER_ACTIONS = ACTIONS.filter(([t]) => t !== 'by_app');
/** For what's done by itself: there's no key to let go of, nor a place on the hub for a plugin. */
const AUTO_ACTIONS = ACTIONS.filter(([t]) => !['hold_keys', 'plugin'].includes(t));
const AUTO_INNER = AUTO_ACTIONS.filter(([t]) => t !== 'by_app');
const MACRO_STEPS = 100;
const MENU_MAX = 30;
const MAX_PAGES = 10;
const WAIT_MAX_MS = 10000;
const TIMING = { hold: [500, 150, 5000], double: [300, 100, 1000] }; // default, min, max (ms)
const PRESETS = ['#FFFFFF', '#FF3B30', '#FF9500', '#FFCC00', '#34C759', '#00C7BE', '#1E88E5', '#5E5CE6', '#B05CF0', '#FF2D96', '#202124', '#000000'];
const LED_MODULES = [['all', 'All modules'], ['base', 'Base'], ['knobs', 'Knobs'], ['sliders', 'Faders']];
const KNOBS = { middle: 'Middle knob', left: 'Left knob', right: 'Right knob' };
const WHEELS = { left: 'Left wheel', right: 'Right wheel' };
/** The fader module's sliders, numbered as the config does, 1 on the left. */
const FADERS = [1, 2, 3, 4, 5];
/** What a fader can set: config `sets`, as the kind the menu shows. */
const FADER_SETS = [['', 'Nothing'], ['volume', 'Master volume'], ['app_in_front', 'Volume of the app in front'],
  ['app_volume', 'Volume of apps you name'], ['mic', 'Microphone level'], ['brightness', 'Monitor brightness'],
  ['hub_brightness', 'Hub screen brightness'], ['midi', 'MIDI control change'], ['obs', 'OBS source volume'],
  ['streamlabs', 'Streamlabs Desktop source volume'], ['light', 'Home Assistant light']];
const bigFirst = (s) => `${s.slice(0, 1).toUpperCase()}${s.slice(1)}`;
/** The menu's kind for a fader's `sets`. */
function faderKind(s) {
  if (!s) return '';
  if (typeof s === 'string') return s;
  if (s.monitor !== undefined) return 'brightness';
  return Object.keys(s)[0] || '';
}
/** A few words for what a fader sets, to name it on the board: page content, so names of the
    person's own (a label, an app, a source, a light) stay as written. */
function faderLabel(f) {
  if (f?.label) return raw(f.label);
  const s = f?.sets;
  const k = faderKind(s);
  if (!k) return null;
  if (k === 'app_volume') {
    const all = listOf(s.app_volume);
    return raw(all.length ? `${bigFirst(all[0])}${all.length > 1 ? ` +${all.length - 1}` : ''}` : '');
  }
  if (k === 'brightness' && s.monitor) return `Monitor ${s.monitor}`;
  if (k === 'midi') return `CC ${s.midi?.cc ?? ''}`;
  if (k === 'obs' || k === 'streamlabs') return raw(s[k]);
  if (k === 'light') return raw(String(s.light || '').split('.').pop().replace(/_/g, ' '));
  return { volume: 'Volume', app_in_front: 'App in front', mic: 'Mic level', brightness: 'Brightness', hub_brightness: 'Hub screens' }[k] || k;
}
function faderTitle(n) { return `Fader ${n}`; }
/** How far down fader `i` (from 0) stands, 0..1, for the board: as the hub last said, or half way. */
function faderDown(i) {
  const v = S.faderAt?.[i];
  return v === undefined ? 0.5 : (100 - v) / 100;
}

const NAMED_KEYS = new Set(['ctrl', 'control', 'shift', 'alt', 'win', 'windows', 'meta', 'super', 'cmd', 'enter',
  'return', 'esc', 'escape', 'tab', 'space', 'backspace', 'delete', 'del', 'insert', 'ins', 'home', 'end',
  'pageup', 'pgup', 'pagedown', 'pgdn', 'up', 'down', 'left', 'right', 'plus', 'printscreen', 'prtsc', 'pause',
  'capslock', 'numlock', 'scrolllock', ...[...'0123456789'].map((d) => `num${d}`)]);

function comboProblem(s) {
  if (!s || !s.trim()) return 'Type a shortcut, or press Record and then the keys.';
  for (const part of s.split('+')) {
    const p = part.trim().toLowerCase();
    if (NAMED_KEYS.has(p) || [...p].length === 1) continue;
    if (/^f\d+$/.test(p)) {
      const n = Number(p.slice(1));
      if (n >= 1 && n <= 24) continue;
      return 'F keys go from f1 to f24.';
    }
    return `“${part.trim()}” is not a key name MisterHUB knows.`;
  }
  return null;
}

const CODE_KEYS = {
  Enter: 'enter', NumpadEnter: 'enter', Escape: 'esc', Tab: 'tab', Space: 'space', Backspace: 'backspace',
  Delete: 'delete', Insert: 'insert', Home: 'home', End: 'end', PageUp: 'pageup', PageDown: 'pagedown',
  ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Minus: '-', Equal: '=',
  BracketLeft: '[', BracketRight: ']', Backslash: '\\', Semicolon: ';', Quote: "'", Comma: ',',
  Period: '.', Slash: '/', Backquote: '`', NumpadAdd: 'plus', NumpadSubtract: '-', NumpadMultiply: '*',
  NumpadDivide: '/', NumpadDecimal: '.', PrintScreen: 'printscreen', Pause: 'pause', CapsLock: 'capslock',
  NumLock: 'numlock', ScrollLock: 'scrolllock',
};
/** What each key types by itself on the user's keyboard, by its `code`, where that can be asked. */
let keyboardMap = null;
function readKeyboard() {
  // Read again each time: Windows switches between keyboards, too.
  try { navigator.keyboard?.getLayoutMap().then((m) => { keyboardMap = m; }, () => {}); } catch { /* Not told here. */ }
}
/** Characters a shortcut can name a key by: those of Latin keyboards. Others stay on when the
 * keyboard is switched, so there the key goes by its Latin letter. */
const typedKey = (c) => {
  const low = (c || '').toLowerCase();
  return /^[!-~\u00a1-\u024f]$/.test(low) ? (low === '+' ? 'plus' : low) : null;
};
/** The name of the key of `e`: what it types on this keyboard, without Shift and the like. */
function keyName(e) {
  const c = e.code;
  if (/^Numpad\d$/.test(c)) return c.slice(6);
  if (/^F\d{1,2}$/.test(c)) return c.toLowerCase();
  const own = /^(Key[A-Z]|Digit\d|Minus|Equal|Bracket(Left|Right)|Backslash|Semicolon|Quote|Comma|Period|Slash|Backquote|Intl.+)$/.test(c);
  if (!own) return CODE_KEYS[c] || typedKey(e.key);
  const plain = !e.ctrlKey && !e.altKey && !e.metaKey && !altGr(e);
  if (plain && !e.shiftKey && e.key === e.key?.toLowerCase() && typedKey(e.key)) return typedKey(e.key);
  const typed = typedKey(keyboardMap?.get(c));
  if (typed) return typed;
  // With Shift a letter is still that letter, but 1 is “!”.
  if (plain && e.key?.toLowerCase() !== e.key?.toUpperCase() && typedKey(e.key)) return typedKey(e.key);
  if (e.keyCode >= 65 && e.keyCode <= 90) return String.fromCharCode(e.keyCode).toLowerCase();
  return /^Key/.test(c) ? c.slice(3).toLowerCase() : /^Digit/.test(c) ? c.slice(5) : CODE_KEYS[c] || typedKey(e.key);
}
/** Whether AltGr is down, which Windows takes for Ctrl and Alt together, but the page is told of
 * neither. */
const altGr = (e) => /Windows/.test(navigator.userAgent) && !!e.getModifierState?.('AltGraph');
/** The modifiers down as `e` came, by their names in a shortcut. */
const modsOf = (e) => ({ ctrl: e.ctrlKey || altGr(e), shift: e.shiftKey, alt: e.altKey || altGr(e), win: e.metaKey });

/** LED settings at one level for one module: its own section, then the shared fields. */
function lightAt(l, m) {
  l = l || {};
  const own = l[m] || {};
  const color = own.color ?? l.color;
  // A color without an effect is a steady color here, whatever the level below says.
  return { effect: own.effect ?? l.effect ?? (color ? 'static' : undefined), color, brightness: own.brightness ?? l.brightness };
}
/** What the service sets on `m` under profile `p` (profile lighting, then its bases', over the top-level one). */
function lightFor(p, m) {
  const a = lightAt(partOf(p, 'lighting'), m);
  const b = lightAt(S.doc.lighting, m);
  return { effect: a.effect ?? b.effect, color: a.color ?? b.color, brightness: a.brightness ?? b.brightness };
}

/** How LEDs set to `l` look now: their effect, color (null: the effect's own) and level, 0 to 1. */
function ledLook(l, override) {
  const color = override || l.color;
  // Left alone, the modules run a rainbow of their own.
  let effect = l.effect ?? (color ? 'static' : 'rainbow');
  // The lights switch, over every profile.
  if (S.lights === 'off') effect = 'off';
  const level = S.lights === 'dim' ? Math.max(1, Math.round((l.brightness ?? 100) * 0.25)) : l.brightness ?? 100;
  return { effect, color: COLOR_EFFECTS.includes(effect) ? color || '#FFFFFF' : null, level: effect === 'off' ? 0 : level / 100 };
}

/** What `look` lights: a layer over a part of the picture, moving as the effect does (app.css).
 * They're all in step, and stay so when the picture is drawn again. */
function lit(look, cls = '') {
  return h('i', {
    class: `lit fx-${look.effect}${cls ? ` ${cls}` : ''}`, 'aria-hidden': 'true',
    // Low levels look brighter than they measure.
    style: { '--L': look.color, '--lvl': look.level ? (0.25 + 0.75 * look.level).toFixed(2) : '0', '--since': `${-(performance.now() / 1000).toFixed(2)}s` },
  });
}

/* Profiles built on another (`base`): whatever a profile leaves out comes from its base, the
   way the service merges them (inherit.rs). Reading goes through keyOf and view(); edits go
   to the profile itself, and an edit to a key it took from its base makes the key its own. */
const BASE_DEPTH = 8;
/** Copies of keys taken from a base → the name of the profile they came from. */
const FROM = new WeakMap();

/** The profile `p` is built on, if it names one that exists. */
function baseOf(p) {
  return p?.base ? S.doc.profiles.find((q) => q.name === p.base && q !== p) || null : null;
}
/** `p`, its base, that one's base... */
function chainOf(p) {
  const out = [];
  for (let q = p; q && out.length < BASE_DEPTH && !out.includes(q); q = baseOf(q)) out.push(q);
  return out;
}
/* Pages: a profile with one page lists its keys under `keys`; one with more lists them under
   `pages`, each `{ name, keys }`. Settings edits one page at a time (curPage). */
/** How many pages of keys `p` has. */
const pageCount = (p) => p?.pages?.length || 1;
/** The page of profile `p` (by name) open here, from 0. */
const pageOpen = (p) => Math.min(S.pageOf?.[p?.name] || 0, pageCount(p) - 1);
/** The page of the profile being edited. */
const curPage = () => pageOpen(P());
/** Open page `n` of the profile being edited. */
function setCurPage(n) {
  S.hubPage = null; // chosen here, so a page the hub turned to meanwhile is stale
  (S.pageOf ||= {})[P().name] = n;
}
/** Which of its pages `p` shows when the profile built on it is on page `n`: the same one, or
    its first when it has fewer (as inherit.rs fills them). */
const pageFor = (p, n) => (n < pageCount(p) ? n : 0);
/** `p`'s own list of keys on page `n`, as written (may be missing). */
const pageKeys = (p, n) => (p.pages?.length ? p.pages[n]?.keys : p.keys);
/** Replace `p`'s own keys on page `n` (default: the page open). */
function setPageKeys(p, keys, n = pageOpen(p)) {
  if (p.pages?.length) p.pages[n].keys = keys;
  else p.keys = keys;
}
/** Make key `i` on page `n` (default: the page open) `k`, or nothing (`null`). */
function putKey(p, i, k, n = pageOpen(p)) {
  const keys = (pageKeys(p, n) || []).filter((x) => x.key !== i);
  if (k) keys.push(k);
  setPageKeys(p, keys, n);
}
/** Readings and the like made by view(): they hold one page, already filled in. */
const VIEWS = new WeakSet();
const ownKey = (p, i, n) => (pageKeys(p, n) || []).find((k) => k.key === i);
/** Key `i` as the hub shows it under `p` on page `n` (default: the page open): its own, or a
    copy of its base's (see inheritedFrom). */
function keyOf(p, i, n = VIEWS.has(p) ? 0 : pageOpen(p)) {
  if (VIEWS.has(p)) return ownKey(p, i, 0);
  let m = n;
  for (const q of chainOf(p)) {
    m = pageFor(q, m);
    const k = ownKey(q, i, m);
    if (!k) continue;
    if (q === p) return k;
    const c = clone(k);
    FROM.set(c, q.name);
    return c;
  }
  return undefined;
}
const inheritedFrom = (k) => (k ? FROM.get(k) : undefined);
/** Whether a key does or shows anything: `{ key: 3 }` alone keeps a base's key off it. */
const keyHas = (k) => !!k && Object.keys(k).some((f) => f !== 'key');
function keyEnsure(p, i, n = pageOpen(p)) {
  let k = ownKey(p, i, n);
  if (!k) {
    const from = keyOf(p, i, n);
    k = from ? { ...clone(from), key: i } : { key: i };
    setPageKeys(p, [...(pageKeys(p, n) || []), k], n);
  }
  return k;
}
const isObj = (v) => !!v && typeof v === 'object' && !Array.isArray(v);
/** `own` with what it leaves out filled from `base`, `depth` levels down. */
function over(own, base, depth) {
  if (own === undefined) return base === undefined ? undefined : clone(base);
  if (depth === 0 || !isObj(own) || !isObj(base)) return clone(own);
  const o = clone(own);
  for (const [k, v] of Object.entries(base)) o[k] = k in o ? over(o[k], v, depth - 1) : clone(v);
  return o;
}
/** `p.keypad`, `.dial`, `.knobs`, `.wheels`, `.faders` or `.lighting` with its bases filled in. */
function partOf(p, part) {
  const depth = ['knobs', 'wheels', 'faders', 'lighting'].includes(part) ? 2 : 1;
  let out;
  for (const q of chainOf(p).reverse()) {
    // A menu or a plugin has the whole dial: a base's goes once the dial gets something of its own.
    if (part === 'dial' && out && DIAL_OWN.some((f) => q.dial?.[f] !== undefined)) { out = { ...out }; delete out.menu; delete out.jobs; delete out.plugin; }
    // So do a base knob's further jobs.
    if (part === 'knobs' && out) {
      out = clone(out);
      for (const [pos, k] of Object.entries(q.knobs || {})) if (out[pos] && ['turn', 'press', 'plugin'].some((f) => k[f] !== undefined)) delete out[pos].jobs;
    }
    out = over(q[part], out, depth);
  }
  return out;
}
const DIAL_OWN = ['turn', 'press', 'screen', 'menu', 'jobs', 'plugin'];
/** `p` as the hub sees it on page `n` (default: the page open): every part and key with its
    bases filled in, that page's keys as `keys`. Only for reading. */
function view(p, n = pageOpen(p)) {
  const v = { ...p };
  for (const part of ['keypad', 'dial', 'knobs', 'wheels', 'faders', 'lighting']) {
    const x = partOf(p, part);
    if (x === undefined) delete v[part]; else v[part] = x;
  }
  delete v.pages;
  v.keys = [];
  for (let i = 0; i < 15; i++) { const k = keyOf(p, i, n); if (k) v.keys.push(k); }
  VIEWS.add(v);
  return v;
}
/** `p` standing on its own: its bases written into it, page by page. */
function baked(p) {
  const v = clone(view(p, 0));
  delete v.base;
  if (p.pages?.length) {
    delete v.keys;
    v.pages = p.pages.map((pg, n) => {
      const out = clone(pg);
      out.keys = clone(view(p, n).keys).filter(keyHas);
      return out;
    });
  } else {
    v.keys = v.keys.filter(keyHas);
  }
  return v;
}
const fileUrl = (path) => `/file?p=${encodeURIComponent(path)}`;
const cssUrl = (path) => `url("${fileUrl(path)}")`;
/** An installed app's icon, read from Windows: by the name a key gives, or by its Start menu id. */
const appIconUrl = (name) => `/appicon?name=${encodeURIComponent(name)}`;
const appIdIconUrl = (id) => `/appicon?id=${encodeURIComponent(id)}`;

/** The apps installed on this PC, as the Start menu lists them (asked again now and then). */
let appsAsked = 0;
function loadApps() {
  if (Date.now() - appsAsked < 60000) return;
  appsAsked = Date.now();
  MH.call('installedApps').then((list) => {
    if (!Array.isArray(list)) return;

    if (JSON.stringify(list) !== JSON.stringify(S.apps)) { S.apps = list; renderLibrary(); }
  }).catch(() => {});
}
window.addEventListener('focus', loadApps);

/** The installed app `name` means, as MisterHUB finds it: exact name, program, then the name
 * written another way (`applemusic` for Apple Music). */
function appFor(name) {
  if (!S.apps || !name) return null;
  const n = String(name).trim().toLowerCase();
  const prog = n.replace(/\.exe$/, '');
  const norm = (s) => s.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
  return S.apps.find((a) => a.name.toLowerCase() === n)
    || S.apps.find((a) => a.program?.toLowerCase() === prog)
    || S.apps.find((a) => norm(a.name) === norm(n)) || null;
}

/** The first of the installed apps that `rules` name. */
function installedOf(rules) {
  for (const rule of rules) {
    const app = appFor(String(rule).split(':')[0]);
    if (app) return app;
  }
  return null;
}

/** The first of a profile's apps that is installed here. One followed by its window's title
 * (`chrome: YouTube`) runs in a program others share, so the profile's own icon says more: that
 * program only stands for a profile without one. */
function profileApp(p) {
  const rules = (p?.apps || []).map(String);
  return installedOf(rules.filter((r) => !r.includes(':'))) || (p?.icon ? null : installedOf(rules));
}

/** The installed app a gallery entry is for: by its program, else by its name, as a game
 * started by its launcher has. */
const entryApp = (e) => installedOf((e.apps || []).filter((r) => !String(r).includes(':'))) || appFor(e.title);

const appImg = (app, cls) => h('img', { class: cls, src: appIdIconUrl(app.id), alt: '', draggable: 'false' });

/** A profile's icon: the first of its apps installed here, else the icon it names. */
function profileIcon(p, cls = 'pp-icon') {
  const app = profileApp(p);
  if (app) return appImg(app, cls);
  const g = p?.icon ? iconEl(p.icon) : null;
  return g ? h('span', { class: cls }, g) : null;
}

/** A tile with `name`'s first letter, colored by the name: for an app that isn't installed
 * here and has no logo in the gallery. */
function letterTile(name, cls) {
  const s = String(name || '?').trim();
  let hash = 0;
  for (const c of s) hash = (hash * 31 + c.codePointAt(0)) % 360;
  return h('span', { class: `letter-tile ${cls}`, style: { '--hue': String(hash) }, 'aria-hidden': 'true' }, raw([...s][0]?.toUpperCase() || '?'));
}

/** The gallery's logos, as they came: a picture's address, or null for none. */
const LOGOS = new Map();
let logosWaiting = [];
let logosAsked = 0;
/** Get the logos asked for, the newest first and a few at a time. */
function nextLogo() {
  while (logosAsked < 6 && logosWaiting.length) {
    const { id, put } = logosWaiting.pop();
    logosAsked++;
    MH.call('galleryLogo', { id }).catch(() => null).then((src) => {
      LOGOS.set(id, src);
      logosAsked--;
      put(src);
      nextLogo();
    });
  }
}

/**
 * What a gallery entry shows beside its name: the app's own icon when it's installed here, else
 * its logo from where it's published, and until that's there (or if it never comes) the
 * profile's icon or a letter.
 */
function entryIcon(e) {
  const cls = 'card-icon gallery-icon';
  const app = entryApp(e);
  if (app) return appImg(app, cls);
  const plain = () => profileIcon({ icon: e.icon }, cls) || letterTile(e.title, cls);
  if (!e.logo) return plain();
  const img = (src) => h('img', { class: cls, src, alt: '', draggable: 'false' });
  if (LOGOS.get(e.id)) return img(LOGOS.get(e.id));
  const el = plain();
  if (LOGOS.has(e.id)) return el;
  // Only for cards someone gets to see.
  const seen = new IntersectionObserver((rows) => {
    if (!rows.some((r) => r.isIntersecting)) return;
    seen.disconnect();
    logosWaiting = logosWaiting.filter((w) => w.id !== e.id);
    logosWaiting.push({ id: e.id, put: (src) => { if (src && el.isConnected) el.replaceWith(img(src)); } });
    nextLogo();
  }, { rootMargin: '200px' });
  seen.observe(el);
  return el;
}

/** What a `sound` action plays: { file, folder, volume, again, loop, fade_in, fade_out, output }. */
const soundOf = (a) => (typeof a.sound === 'object' ? a.sound : { file: a.sound === 'stop' ? '' : a.sound });
const IN_FRONT = 'app_in_front';
/** What a `close` action closes: { app (undefined: the one in front), force }. */
function closeOf(a) {
  const c = typeof a.close === 'object' ? a.close : { app: a.close };
  return { app: c.app === IN_FRONT ? undefined : c.app, force: !!c.force };
}
/** The app a key shows, as `close` and `running` name it: a program added by its path goes by
 * its file's name. */
const appName = (name) => (/^([a-z]:)?[\\/]/i.test(name) ? name.split(/[\\/]/).pop().replace(/\.[^.]+$/, '') : name);

/** What a key says it shows: “Shows clock”, but “Shows CPU”. */
const shows = (what) => `Shows ${T.lang === 'en' && !/^(Claude|Home Assistant)/.test(what) ? what.replace(/^\p{Lu}(?=\p{Ll})/u, (c) => c.toLowerCase()) : what}`;

function describeAction(a) {
  if (!a) return 'Nothing';
  if (a.keys !== undefined) return a.keys || 'Shortcut';
  if (a.hold_keys !== undefined) return a.hold_keys ? `Hold ${a.hold_keys}` : 'Keys held down';
  if (a.last_profile) return 'Back to the last profile';
  if (a.pin) return a.pin === 'off' ? 'Follow apps again' : 'Stay on this profile';
  if (a.stopwatch) return a.stopwatch === 'reset' ? 'Reset the stopwatch' : 'Start or pause the stopwatch';
  if (a.monitor_input) {
    const names = listOf(a.monitor_input.input).map(inputName);
    return names.length ? `Monitor ${a.monitor_input.monitor || 1}: ${names.join(' / ')}` : 'Monitor input';
  }
  if (a.app_keys) return a.app_keys.keys ? `${a.app_keys.keys} in ${a.app_keys.app || '?'}` : 'Shortcut in another app';
  if (a.text !== undefined) return `Type “${a.text}”`;
  if (a.media) return (MEDIA.find((m) => m[0] === a.media) || [, a.media])[1];
  if (a.volume !== undefined) return `Volume ${a.volume > 0 ? '+' : ''}${a.volume} %`;
  if (a.scroll !== undefined) return `Scroll ${a.scroll}`;
  if (a.run !== undefined) {
    // An app from the Start menu: by its name.
    const shellApp = Array.isArray(a.run) && /^shell:AppsFolder\\/i.test(a.run[1] || '') ? a.run[1].slice(17) : null;
    if (shellApp !== null) return `Open ${S.apps?.find((x) => x.id === shellApp)?.name || 'an app'}`;
    const program = Array.isArray(a.run) ? a.run[0] : a.run;
    return program ? `Open ${program}` : 'Open a program';
  }
  if (a.profile) return `Go to “${a.profile}”`;
  if (a.page !== undefined) return a.page === 'next' ? 'Next page' : a.page === 'previous' ? 'Previous page' : `Page ${a.page}`;
  if (a.lights) return LIGHT_SWITCH_ACTIONS.find(([v]) => v === a.lights)?.[1] || 'Lights switch';
  if (a.lighting) {
    if (a.lighting === 'profile') return 'The profile’s lighting';
    const l = a.lighting;
    const effect = EFFECTS.find(([v]) => v === l.effect)?.[1];
    return effect ? `Lighting: ${effect}` : l.color ? `Lighting: ${l.color}` : `Lighting ${l.brightness} %`;
  }
  if (a.sound !== undefined) {
    if (a.sound === 'stop') return 'Stop sounds';
    const { file, folder } = soundOf(a);
    const name = (p) => p.split(/[\\/]/).filter(Boolean).pop();
    return folder ? `A sound from ${name(folder)}` : file ? `Play ${name(file)}` : 'Play a sound';
  }
  if (a.close !== undefined) {
    const { app, force } = closeOf(a);
    if (!app) return force ? 'Force quit the app in front' : 'Close the app in front';
    return force ? `Force quit ${app}` : `Close ${app}`;
  }
  if (a.by_app) { const apps = Object.keys(a.by_app).filter((k) => k !== OTHER_APP); return apps.length ? `By app: ${apps.join(', ')}` : 'Depends on the app'; }
  if (a.macro) return a.macro.length === 1 ? '1 step' : `${a.macro.length} steps`;
  if (a.plugin) return pluginAction(a.plugin.action)?.action.name || 'A plugin action';
  if (a.app_volume !== undefined) {
    const v = typeof a.app_volume === 'object' ? a.app_volume : { step: a.app_volume };
    if (v.step === 'mute') return v.app ? `Mute ${appsText(v.app)}` : 'Mute the app in front';
    return `${appsText(v.app) || 'App in front'} ${v.step > 0 ? '+' : ''}${v.step} %`;
  }
  if (a.mic !== undefined) return a.mic === 'mute' ? 'Mic on / off' : `Mic ${a.mic > 0 ? '+' : ''}${a.mic} %`;
  if (a.output !== undefined) return a.output === 'next' ? 'Next speakers' : `Sound to ${a.output}`;
  if (a.input !== undefined) return a.input === 'next' ? 'Next microphone' : `Record from ${a.input}`;
  if (a.brightness !== undefined) {
    const b = typeof a.brightness === 'object' ? a.brightness : { step: a.brightness };
    return `${b.monitor ? `Monitor ${b.monitor}` : 'Monitors'} ${b.step > 0 ? '+' : ''}${b.step} %`;
  }
  if (a.hub_brightness !== undefined) return `Hub screens ${a.hub_brightness > 0 ? '+' : ''}${a.hub_brightness} %`;
  if (a.game_keys !== undefined) return a.game_keys ? `Game: ${a.game_keys}` : 'Game hotkey';
  if (a.seek !== undefined) return `Seek ${a.seek > 0 ? '+' : ''}${a.seek} s`;
  if (a.timer !== undefined) return a.timer === 'stop' ? 'Stop the timer' : `Timer ${a.timer} min`;
  if (a.wait !== undefined) return `Wait ${a.wait} ms`;
  if (a.let_go) return 'Let go of the keys';
  if (a.twitch !== undefined) {
    const v = a.twitch;
    const kind = twitchKind(v);
    if (kind === 'say') return `Say “${v.say}”`;
    if (kind === 'ad') return `Play an ad (${v.ad} s)`;
    return TWITCH_DO.find(([k]) => k === kind)?.[1] || 'Twitch';
  }
  if (a.claude !== undefined) return CLAUDE_DO.find(([k]) => k === a.claude)?.[1] || 'Claude Code';
  if (a.discord !== undefined) {
    const v = a.discord;
    if (v.soundboard !== undefined) return v.name ? `Play ${v.name}` : 'Play a sound from its soundboard';
    if (typeof v === 'object') return v.name ? `Join ${v.name}` : 'Join or leave a voice channel';
    return DISCORD_DO.find(([k]) => k === v)?.[1] || 'Discord';
  }
  if (a.obs !== undefined || a.streamlabs !== undefined) {
    const v = a.obs ?? a.streamlabs;
    if (typeof v === 'string') {
      return {
        record: 'Record', stream: 'Stream', pause: 'Pause recording', replay: 'Save replay', virtualcam: 'Virtual camera',
        replay_buffer: 'Replay buffer', studio_mode: 'Studio mode', transition: 'Put the preview on air',
      }[v] || 'OBS';
    }
    switch (obsKind(v)) {
      case 'filter': return `Filter ${v.filter}`;
      case 'source': return v.show === true ? `Show ${v.source}` : v.show === false ? `Hide ${v.source}` : `Show or hide ${v.source}`;
      case 'scene': return `Scene ${v.scene}`;
      case 'preview': return `Preview ${v.preview}`;
      case 'mute': return `Mute ${v.mute}`;
      default: return `Transition ${v.transition}`;
    }
  }
  if (a.home_assistant) {
    const c = a.home_assistant;
    const words = (s) => (s || '').split('.').pop().replace(/_/g, ' ');
    return c.service ? `${words(c.service)}${c.entity ? ` ${words(c.entity)}` : ''}` : 'Home Assistant';
  }
  if (a.midi) {
    const m = a.midi;
    return m.note !== undefined ? `MIDI note ${m.note}` : m.cc !== undefined ? `MIDI CC ${m.cc} = ${m.value ?? ''}` : `MIDI program ${m.program}`;
  }
  return '…';
}

/** A few words for what turning a knob or wheel does, to name it on the board. */
/** turnName(), as page content: a label of the person's own stays as they wrote it. */
const turnLabel = (b) => (b?.label ? raw(b.label) : turnName(b));

function turnName(b) {
  if (b?.label) return b.label;
  if (b?.menu?.length) return 'Menu';
  if (b?.plugin) return pluginAction(b.plugin.action)?.action.name || 'Plugin';
  const t = b?.turn;
  if (!t) return b?.press ? describeAction(b.press) : null;
  if (t.clockwise || t.anticlockwise) {
    const c = t.clockwise, a = t.anticlockwise;
    if (c?.keys === 'ctrl+tab' && a?.keys === 'ctrl+shift+tab') return 'Tabs';
    if (c?.page === 'next' && a?.page === 'previous') return 'Pages';
    if ((c?.keys === 'ctrl+y' || c?.keys === 'shift+ctrl+z' || c?.keys === 'ctrl+shift+z') && a?.keys === 'ctrl+z') return 'Undo / redo';
    if ((c?.keys === 'ctrl+=' || c?.keys === 'ctrl+plus') && a?.keys === 'ctrl+-') return 'Zoom';
    return c ? describeAction(c) : describeAction(a);
  }
  if (t.volume !== undefined) return 'Volume';
  if (t.scroll !== undefined) return 'Scroll';
  if (t.app_volume !== undefined) {
    const app = typeof t.app_volume === 'object' ? t.app_volume.app : null;
    return app?.length ? `${bigFirst(appsText(app))} volume` : 'App volume';
  }
  if (t.mic !== undefined) return 'Mic level';
  if (t.seek !== undefined) return 'Seek';
  if (t.brightness !== undefined) return 'Brightness';
  if (t.hub_brightness !== undefined) return 'Hub screens';
  return describeAction(t);
}

/** A name for what a knob, wheel or the dial does, shown on the board (not on the hub). */
function nameField(obj, ensure, tag) {
  const own = obj();
  return field('Name', h('input', {
    type: 'text', value: own?.label || '', placeholder: turnName({ ...own, label: undefined }) || 'What it does',
    'aria-label': 'Name',
    oninput: (e) => commit(() => setOrDel(ensure(), 'label', e.target.value.trim() || undefined), { panel: false, tag }),
  }));
}

/* ------------------------------------------------------------------ the action list */

/**
 * Ready-made actions, as in Stream Deck's list. Each goes on a key (`action`, or a live reading
 * as `show`) with a title, icon and color, and on a knob, wheel or the dial (`turn`, and
 * `press`, or `action` as the press).
 */
const LIBRARY = [
  ['Media', [
    { name: 'Play / pause', icon: 'play', label: 'Play', action: { media: 'play_pause' } },
    { name: 'Next track', icon: 'next', label: 'Next', action: { media: 'next' } },
    { name: 'Previous track', icon: 'previous', label: 'Back', action: { media: 'previous' } },
    { name: 'Stop', icon: 'stop', action: { media: 'stop' } },
    { name: 'Change track', icon: 'music', turn: { clockwise: { media: 'next' }, anticlockwise: { media: 'previous' } }, press: { media: 'play_pause' } },
    { name: 'Skip ahead', icon: 'forward', label: '+10 s', action: { seek: 10 }, turn: { seek: 5 } },
    { name: 'Skip back', icon: 'back', label: '−10 s', action: { seek: -10 } },
  ]],
  ['Sound', [
    { name: 'Volume', icon: 'mixer', turn: { volume: 2 }, press: { media: 'mute' } },
    { name: 'Volume up', icon: 'volume', label: 'Vol +', action: { volume: 5 } },
    { name: 'Volume down', icon: 'volume-low', label: 'Vol −', action: { volume: -5 } },
    { name: 'Mute', icon: 'mute', action: { media: 'mute' }, looks: [{ when: 'muted', color: '#C62828' }] },
    { name: 'App volume', icon: 'music', turn: { app_volume: 2 }, press: { app_volume: 'mute' } },
    { name: 'Microphone on / off', icon: 'mic', label: 'Mic', action: { mic: 'mute' }, looks: [{ when: 'mic_muted', icon: 'mic-off', color: '#C62828' }] },
    { name: 'Microphone level', icon: 'mic', turn: { mic: 2 }, press: { mic: 'mute' } },
    { name: 'Push to talk', icon: 'mic', label: 'Talk', action: { hold_keys: '' } },
    { name: 'Next speakers', icon: 'speaker', label: 'Speakers', action: { output: 'next' } },
    { name: 'Next microphone', icon: 'headphones', label: 'Mic in', action: { input: 'next' } },
    { name: 'Play a sound', icon: 'music', label: 'Sound', action: { sound: '' } },
    { name: 'A random sound', icon: 'tabler:arrows-shuffle', label: 'Random', action: { sound: { folder: '' } } },
    { name: 'Stop sounds', icon: 'stop', label: 'Quiet', action: { sound: 'stop' } },
  ]],
  ['Windows', [
    { name: 'Copy', icon: 'copy', action: { keys: 'ctrl+c' } },
    { name: 'Paste', icon: 'paste', action: { keys: 'ctrl+v' } },
    { name: 'Cut', icon: 'cut', action: { keys: 'ctrl+x' } },
    { name: 'Undo', icon: 'undo', action: { keys: 'ctrl+z' } },
    { name: 'Redo', icon: 'redo', action: { keys: 'ctrl+y' } },
    { name: 'Undo / redo', icon: 'undo', turn: { clockwise: { keys: 'ctrl+y' }, anticlockwise: { keys: 'ctrl+z' } } },
    { name: 'Screenshot', icon: 'screenshot', label: 'Snip', action: { keys: 'win+shift+s' } },
    { name: 'Show desktop', icon: 'monitor', label: 'Desktop', action: { keys: 'win+d' } },
    { name: 'Switch apps', icon: 'window', label: 'Switch', action: { keys: 'alt+tab' } },
    { name: 'Close the app in front', icon: 'close', label: 'Close', action: { close: IN_FRONT } },
    { name: 'File Explorer', icon: 'folder', label: 'Files', action: { keys: 'win+e' } },
    { name: 'Task Manager', icon: 'settings', label: 'Tasks', action: { keys: 'ctrl+shift+esc' } },
    { name: 'Lock the PC', icon: 'lock', label: 'Lock', action: { run: ['rundll32.exe', 'user32.dll,LockWorkStation'] } },
    { name: 'Scroll', icon: 'down', turn: { scroll: 1 } },
    { name: 'Browser tabs', icon: 'web', turn: { clockwise: { keys: 'ctrl+tab' }, anticlockwise: { keys: 'ctrl+shift+tab' } } },
    { name: 'Zoom', icon: 'zoom-in', turn: { clockwise: { keys: 'ctrl+=' }, anticlockwise: { keys: 'ctrl+-' } } },
    { name: 'Monitor brightness', icon: 'brightness', label: 'Bright +', action: { brightness: 10 }, turn: { brightness: 5 } },
    { name: 'Switch the monitor’s input', icon: 'monitor', label: 'Input', action: { monitor_input: { input: ['dp1', 'hdmi1'] } } },
    { name: 'Hub brightness', icon: 'light', label: 'Hub +', action: { hub_brightness: 10 }, turn: { hub_brightness: 5 } },
  ]],
  ['Open and type', [
    { name: 'Open a program', icon: 'folder', label: 'App', action: { run: '' } },
    { name: 'Open a website', icon: 'web', label: 'Web', action: { run: ['explorer.exe', 'https://'] } },
    { name: 'Keyboard shortcut', icon: 'keyboard', label: '', action: { keys: '' } },
    { name: 'Type text', icon: 'edit', label: 'Text', action: { text: '' } },
    { name: 'Several steps', icon: 'code', label: 'Macro', action: { macro: [{ keys: '' }] } },
    { name: 'Game hotkey', icon: 'game', label: 'Game', action: { game_keys: '' } },
    { name: 'Timer', icon: 'stopwatch', label: '25 min', action: { timer: 25 } },
    { name: 'Stop the timer', icon: 'stop', label: 'Stop', action: { timer: 'stop' } },
    { name: 'Start or pause the stopwatch', icon: 'stopwatch', label: 'Start', action: { stopwatch: 'start' } },
    { name: 'Reset the stopwatch', icon: 'undo', label: 'Reset', action: { stopwatch: 'reset' } },
  ]],
];
const LIVE_ICONS = {
  clock: 'clock', volume: 'volume', app_volume: 'music', cpu: 'bolt', ram: 'bolt', gpu: 'monitor', now_playing: 'music',
  mic: 'mic', timer: 'stopwatch', weather: 'cloud', cpu_temp: 'bolt', gpu_temp: 'bolt',
  net_down: 'down', net_up: 'up', disk: 'save', battery: 'bolt', stopwatch: 'stopwatch', claude: 'robot', home: 'home',
};
/** What people also call the things in the list, for its search. */
const ALSO = {
  'Play / pause': 'music song video resume',
  'Next track': 'skip song music',
  'Previous track': 'last song music',
  'Volume': 'sound loudness louder quieter knob',
  'Volume up': 'louder sound',
  'Volume down': 'quieter softer sound',
  'Mute': 'silence sound off',
  'App volume': 'mixer louder quieter sound program',
  'Microphone on / off': 'mute unmute mic talk voice',
  'Microphone level': 'mic volume gain louder quieter',
  'Push to talk': 'ptt mic voice hold keys discord teamspeak',
  'Next speakers': 'headphones headset audio output switch sound device',
  'Next microphone': 'headset mic audio input switch device',
  'Play a sound': 'soundboard effect mp3 clip',
  'A random sound': 'soundboard effect clip shuffle',
  'Screenshot': 'snip capture print screen picture',
  'Show desktop': 'minimize all windows',
  'Switch apps': 'alt tab window program',
  'Close the app in front': 'quit exit program window',
  'File Explorer': 'folder files documents',
  'Task Manager': 'processes kill frozen',
  'Lock the PC': 'sign out screen away',
  'Browser tabs': 'web internet page',
  'Zoom': 'bigger smaller magnify',
  'Monitor brightness': 'screen display dim brighter',
  'Hub brightness': 'keys screens dim brighter',
  'Switch the monitor’s input': 'screen display hdmi displayport kvm source',
  'Stay on this profile': 'pin lock keep follow apps',
  'Download speed': 'network internet traffic',
  'Upload speed': 'network internet traffic',
  'Disk': 'drive ssd storage activity',
  'Battery': 'laptop power charge',
  'Open a program': 'start launch run app exe',
  'Open a website': 'link url browser internet page',
  'Keyboard shortcut': 'hotkey keys combination press',
  'Type text': 'write snippet paste words',
  'Several steps': 'macro sequence multi action',
  'Timer': 'countdown clock stopwatch pomodoro',
  'Lights off / on': 'led rgb glow',
  'Record': 'recording capture video',
  'Stream': 'go live broadcast',
  'A Claude Code session': 'ai agent assistant coding robot',
  'Switch something on or off': 'home assistant light lamp plug smart',
  'What something reads': 'home assistant sensor temperature humidity state smart',
  'Brighter or dimmer': 'home assistant light lamp dim smart',
  'Turn on a scene': 'home assistant light mood smart',
  'Allow what Claude asks': 'ai agent permission yes approve',
  'Deny what Claude asks': 'ai agent permission no refuse',
};
/** Whether something in the list, from group `g`, is what `q` looks for: each word of it is in
 * the name, the title it gives a key, its group or what people also call it. */
function matches(a, g, q) {
  const about = [a.name, a.label, a.from, g, a.mine === undefined ? ALSO[a.name] : null].filter(Boolean);
  const all = about.flatMap((s) => [s, tr(s)]).join(' ').toLowerCase();
  return q.split(/\s+/).every((word) => all.includes(word));
}
const ON_WHAT = { key: 'a key', dial: 'the dial', knob: 'a knob', wheel: 'a scroll wheel' };

/** The list's groups, with the profiles, live readings and installed plugins of now. */
function libraryGroups() {
  const mine = (LIB().actions || []).map(savedItem);
  const groups = mine.length ? [['My actions', mine], ...LIBRARY] : [...LIBRARY];
  const others = S.doc.profiles.filter((_, i) => i !== S.p);
  if (others.length) {
    groups.push(['Profiles', others.map((p) => ({ name: `Go to “${p.name}”`, icon: 'forward', label: p.name, action: { profile: p.name } }))]);
  }
  const profiles = groups.find(([g]) => g === 'Profiles') || ['Profiles', []];
  if (!groups.includes(profiles)) groups.push(profiles);
  if (others.length) profiles[1].push({ name: 'Back to the last profile', icon: 'undo', label: 'Back', action: { last_profile: true } });
  profiles[1].push({ name: 'Stay on this profile', icon: 'pin', label: 'Pin', action: { pin: 'toggle' } });
  groups.push(['Lights', [
    { name: 'Lights off / on', icon: 'light', label: 'Lights', action: { lights: 'toggle' } },
    { name: 'Lights on, dim, off', icon: 'tabler:sun-low', label: 'Lights', action: { lights: 'cycle' } },
    { name: 'Red lights', icon: 'light', label: 'Red', color: '#7F1D1D', action: { lighting: { effect: 'static', color: '#FF0000' } } },
    { name: 'Breathing lights', icon: 'light', label: 'Breathe', action: { lighting: { effect: 'breathing', color: '#1E88E5' } } },
    { name: 'Rainbow lights', icon: 'light', label: 'Rainbow', action: { lighting: { effect: 'rainbow' } } },
    { name: 'Back to the profile’s lighting', icon: 'undo', label: 'Lights', action: { lighting: 'profile' } },
  ]]);
  if (S.doc.obs) {
    groups.push(['OBS Studio', [
      { name: 'Record', icon: 'record', label: 'Record', action: { obs: 'record' } },
      { name: 'Stream', icon: 'tabler:broadcast', label: 'Stream', action: { obs: 'stream' } },
      ...(S.obsLists?.scenes || []).map((scene) => ({ name: `Scene ${scene}`, icon: 'tabler:slideshow', label: scene, action: { obs: { scene } } })),
      { name: 'Switch scene', icon: 'tabler:slideshow', label: 'Scene', action: { obs: { scene: '' } } },
      { name: 'Show or hide a source', icon: 'tabler:eye', label: 'Source', action: { obs: { source: '' } } },
      { name: 'Turn a filter on or off', icon: 'tabler:filter', label: 'Filter', action: { obs: { filter: '', source: '' } } },
      { name: 'Mute or unmute a source', icon: 'mute', label: 'Mute', action: { obs: { mute: '' } } },
      { name: 'Save the replay buffer', icon: 'save', label: 'Replay', action: { obs: 'replay' } },
      { name: 'Virtual camera', icon: 'video', label: 'Camera', action: { obs: 'virtualcam' } },
      { name: 'Put the preview on air', icon: 'forward', label: 'On air', action: { obs: 'transition' } },
    ]]);
  }
  if (S.doc.streamlabs) {
    groups.push(['Streamlabs Desktop', [
      { name: 'Record', icon: 'record', label: 'Record', action: { streamlabs: 'record' } },
      { name: 'Stream', icon: 'stream', label: 'Stream', action: { streamlabs: 'stream' } },
      ...(S.slLists?.scenes || []).map(({ name }) => ({ name: `Scene ${name}`, icon: 'tabler:slideshow', label: name, action: { streamlabs: { scene: name } } })),
      { name: 'Switch scene', icon: 'tabler:slideshow', label: 'Scene', action: { streamlabs: { scene: '' } } },
      { name: 'Show or hide a source', icon: 'video', label: 'Source', action: { streamlabs: { source: '' } } },
      { name: 'Mute or unmute a source', icon: 'mute', label: 'Mute', action: { streamlabs: { mute: '' } } },
      { name: 'Save the replay buffer', icon: 'save', label: 'Replay', action: { streamlabs: 'replay' } },
      { name: 'Put the preview on air', icon: 'forward', label: 'On air', action: { streamlabs: 'transition' } },
    ]]);
  }
  if (S.doc.twitch) {
    groups.push(['Twitch', [
      { name: 'Make a clip', icon: 'video', label: 'Clip', action: { twitch: 'clip' } },
      { name: 'Mark this moment', icon: 'flag', label: 'Marker', action: { twitch: 'marker' } },
      { name: 'Say something in your chat', icon: 'chat', label: 'Say', action: { twitch: { say: '' } } },
      { name: 'Play an ad', icon: 'play', label: 'Ad', action: { twitch: { ad: 60 } } },
      { name: 'Put off the next ad', icon: 'stopwatch', label: 'Snooze ad', action: { twitch: 'snooze_ad' } },
      { name: 'Slow chat on or off', icon: 'chat', label: 'Slow chat', action: { twitch: 'slow_chat' } },
      { name: 'Followers-only chat on or off', icon: 'heart', label: 'Followers', action: { twitch: 'followers_only' } },
      { name: 'Shield mode on or off', icon: 'lock', label: 'Shield', action: { twitch: 'shield' } },
      { name: 'Clear the chat', icon: 'delete', label: 'Clear chat', action: { twitch: 'clear_chat' } },
    ]]);
  }
  if (S.doc.discord) {
    groups.push(['Discord', [
      { name: 'Mute or unmute', icon: 'mic-off', label: 'Mute', action: { discord: 'mute' } },
      { name: 'Deafen or hear again', icon: 'headphones', label: 'Deafen', action: { discord: 'deafen' } },
      { name: 'Join or leave a voice channel', icon: 'people', label: 'Join', action: { discord: { join: '' } } },
      { name: 'Leave the voice channel', icon: 'phone', label: 'Leave', action: { discord: 'leave' } },
      { name: 'Push to talk on or off', icon: 'mic', label: 'Push to talk', action: { discord: 'push_to_talk' } },
    ]]);
  }
  if (S.doc.claude?.enabled) {
    groups.push(['Claude Code', [
      { name: 'A Claude Code session', icon: 'robot', show: 'claude', action: { claude: 'open' } },
      ...(S.doc.claude.answer ? [
        { name: 'Allow what Claude asks', icon: 'check', label: 'Allow', color: '#1B5E20', action: { claude: 'allow' } },
        { name: 'Deny what Claude asks', icon: 'close', label: 'Deny', color: '#7F1D1D', action: { claude: 'deny' } },
      ] : []),
    ]]);
  }
  if (S.doc.home_assistant) {
    groups.push(['Home Assistant', [
      { name: 'Switch something on or off', icon: 'light', label: 'Lamp', action: { home_assistant: { service: 'homeassistant.toggle' } } },
      { name: 'What something reads', icon: 'home', show: 'home' },
      { name: 'Brighter or dimmer', icon: 'brightness', turn: {
        clockwise: { home_assistant: { service: 'light.turn_on', data: { brightness_step_pct: 5 } } },
        anticlockwise: { home_assistant: { service: 'light.turn_on', data: { brightness_step_pct: -5 } } },
      } },
      { name: 'Turn on a scene', icon: 'star', label: 'Scene', action: { home_assistant: { service: 'scene.turn_on' } } },
    ]]);
  }
  groups.push(['Pages', [
    { name: 'Next page', icon: 'forward', label: 'More', action: { page: 'next' } },
    { name: 'Previous page', icon: 'back', label: 'Back', action: { page: 'previous' } },
    { name: 'Turn pages', icon: 'forward', turn: { clockwise: { page: 'next' }, anticlockwise: { page: 'previous' } }, press: { page: 1 } },
  ]]);
  groups.push(['Live tiles', LIVE.filter(([n]) => n !== 'claude' && n !== 'home').map(([n, name]) => ({ name, icon: LIVE_ICONS[n] || 'info', show: n }))]);
  const plugins = (S.plugins?.plugins || []).flatMap((p) => p.actions
    .filter((a) => a.keys || a.dials)
    .map((a) => ({ name: a.name, plugin: a.uuid, keys: a.keys, dials: a.dials, img: a.icon, from: p.name })));
  if (plugins.length) groups.push(['Plugins', plugins]);
  return groups;
}

/** The Apps tab: each installed app as a key that opens it, with its own icon, and the
 * programs added by hand. */
function appItems() {
  const found = (S.apps || []).map((app) => ({
    name: app.name, img: appIdIconUrl(app.id), label: app.name, icon: 'tabler:app-window', appIcon: app.name,
    action: { run: ['explorer.exe', `shell:AppsFolder\\${app.id}`] }, id: `app:${app.name}`,
  }));
  const added = (LIB().programs || []).map((pr, i) => ({
    name: pr.name, img: appIconUrl(pr.path), label: pr.name, icon: 'tabler:app-window', appIcon: pr.path,
    action: { run: [pr.path] }, program: i, from: 'Added by you',
  }));
  return [...found, ...added].sort((a, b) => a.name.localeCompare(b.name));
}

/* ------------------------------------------------------------------ the lists' own edits */

/** `[library]` in the config: your own actions, programs added by hand, what's hidden. */
const LIB = () => S.doc?.library || {};

/** Change `[library]`, leaving out what's empty. Undo takes it back like any change. */
function libEdit(fn) {
  commit((d) => {
    const l = (d.library ||= {});
    fn(l);
    for (const f of ['actions', 'programs', 'hidden']) if (Array.isArray(l[f]) && !l[f].length) delete l[f];
    if (!Object.keys(l).length) delete d.library;
  });
  renderLibrary();
}

/** One of your own actions, as the list shows it. On a key it goes on whole; on a knob, wheel
 * or the dial, what it does. */
function savedItem(s, i) {
  const { name, ...what } = s;
  const a = { name, mine: i, saved: what, icon: what.icon, label: what.label };
  if (what.app_icon) a.img = appIconUrl(what.app_icon);
  for (const f of ['action', 'show', 'turn', 'press']) if (what[f]) a[f] = what[f];
  if (!a.action && !a.show && what.press) a.action = what.press;
  return a;
}

/** Save what the selected key, knob, wheel or dial does as an action of your own. */
async function saveAsAction(sel = S.sel) {
  let what = null;
  let suggest = '';
  if (sel.t === 'key') {
    const k = keyOf(P(), sel.i);
    if (!keyHas(k)) { toast('That key does nothing yet: there is nothing to save.'); return; }
    if (k.plugin) { toast('A plugin’s key can’t be saved as an action: its settings belong to that key.'); return; }
    what = keyCopy(k);
    suggest = k.label || '';
  } else if (['dial', 'knob', 'wheel'].includes(sel.t)) {
    const v = view(P());
    const o = sel.t === 'dial' ? v.dial : sel.t === 'knob' ? v.knobs?.[sel.pos] : v.wheels?.[sel.side];
    if (o?.menu?.length) { toast('The dial’s menu can’t be saved as an action. Duplicate the profile to keep a copy.'); return; }
    if (!o || o.plugin || !(o.turn || o.press || o.screen)) { toast(`${sel.t === 'dial' ? 'The dial' : `That ${sel.t}`} does nothing yet: there is nothing to save.`); return; }
    what = {};
    if (o.turn) what.turn = clone(o.turn);
    if (o.press) what.press = clone(o.press);
    if (o.screen) what.show = o.screen;
  } else {
    toast('Click the key, knob, wheel or dial that does what you want, then save it.');
    return;
  }
  const name = (await askText('Save as an action', 'Its name in the Actions list', suggest))?.trim();
  if (!name) return;
  const list = LIB().actions || [];
  const same = list.findIndex((s) => s.name.toLowerCase() === name.toLowerCase());
  if (same >= 0 && !await modal({
    title: `Replace “${list[same].name}”?`, text: 'Your action with that name becomes this one.',
    buttons: [{ label: 'Cancel', value: false }, { label: 'Replace', value: true, kind: 'primary' }],
  })) return;
  S.lib.tab = 'actions';
  S.lib.shut.delete('My actions');
  libEdit((l) => {
    const entry = { name, ...what };
    const a = (l.actions ||= []);
    if (same >= 0) a[same] = entry; else a.push(entry);
  });
  toast(`“${name}” is in My actions.`);
}

async function renameSaved(i) {
  const s = LIB().actions?.[i];
  if (!s) return;
  const name = (await askText('Rename action', 'Name', s.name))?.trim();
  if (name && name !== s.name) libEdit((l) => { l.actions[i].name = name; });
}

function deleteSaved(i) {
  const s = LIB().actions?.[i];
  if (!s) return;
  libEdit((l) => { l.actions.splice(i, 1); });
  toast(`“${s.name}” deleted. Undo (Ctrl+Z) brings it back; keys it’s on keep it.`);
}

/** Put a program the Start menu doesn't have on the Apps list. */
async function addProgram() {
  const path = await MH.call('pickProgram');
  if (!path) return;
  const base = path.split(/[\\/]/).pop().replace(/\.[^.]+$/, '');
  const name = (await askText('Add a program', 'Its name in the Apps list', base))?.trim();
  if (!name) return;
  S.lib.tab = 'apps';
  libEdit((l) => { (l.programs ||= []).push({ name, path }); });
}

async function renameProgram(i) {
  const pr = LIB().programs?.[i];
  if (!pr) return;
  const name = (await askText('Rename program', 'Name', pr.name))?.trim();
  if (name && name !== pr.name) libEdit((l) => { l.programs[i].name = name; });
}

function removeProgram(i) {
  const pr = LIB().programs?.[i];
  if (!pr) return;
  libEdit((l) => { l.programs.splice(i, 1); });
  toast(`“${pr.name}” taken off the Apps list. Keys that open it still do.`);
}

/** Hide an action (`group/name`) or app (`app:name`) from the list, or show it again. */
function toggleHidden(id) {
  libEdit((l) => {
    const hid = new Set(l.hidden || []);
    if (hid.has(id)) hid.delete(id); else hid.add(id);
    l.hidden = [...hid].sort((a, b) => a.localeCompare(b));
  });
}

/** Show every hidden app (`apps`) or every hidden action again. */
function showAllHidden(apps) {
  libEdit((l) => { l.hidden = (l.hidden || []).filter((x) => x.startsWith('app:') !== apps); });
}

/** Whether action `a` from the list can go on a control of kind `t`. */
function fits(a, t) {
  if (a.plugin) return t === 'key' ? !!a.keys : (t === 'dial' || t === 'knob') && !!a.dials;
  if (t === 'key') return !!(a.action || a.show);
  if (t === 'wheel') return !!a.turn;
  if (t === 'knob') return !!(a.turn || a.press || a.action);
  if (t === 'dial') return !!(a.turn || a.press || a.action || (a.show && !KEYS_ONLY.includes(a.show)));
  return false;
}

/* ------------------------------------------------------------------ ideas */

const inApp = (app, name, label, ic, keys) => ({ name, label, icon: ic, action: { app_keys: { app, keys } } });
/**
 * Ready-made sets of keys, put on with one click: `keys` are actions as in LIBRARY (or the name
 * of one in the list), `dial` a menu for the dial. `needs` is a page under Settings to set up.
 */
const IDEAS = [
  ['Every day', [
    { name: 'Music', icon: 'music', about: 'Play, skip and set the volume, with what’s playing on a key.',
      keys: ['Previous track', 'Play / pause', 'Next track', { show: 'now_playing' }, 'Volume down', 'Mute', 'Volume up'] },
    { name: 'Focus time', icon: 'stopwatch', about: 'Work for 25 minutes, then rest for 5, with the time left on a key.',
      keys: ['Timer', { name: 'Break', label: 'Break', icon: 'pause', action: { timer: 5 } }, 'Stop the timer', { show: 'timer' }, { show: 'clock' }] },
    { name: 'How the PC is doing', icon: 'monitor', about: 'Processor, memory and graphics load and temperatures, live.',
      keys: [{ show: 'cpu' }, { show: 'ram' }, { show: 'gpu' }, { show: 'cpu_temp' }, { show: 'gpu_temp' }, 'Task Manager'] },
    { name: 'Lights', icon: 'light', about: 'Colors and effects for the hub’s lights, and off.',
      keys: ['Lights off / on', 'Red lights', { name: 'Blue lights', label: 'Blue', icon: 'light', color: '#0D47A1', action: { lighting: { effect: 'static', color: '#1E88E5' } } },
        'Breathing lights', 'Rainbow lights', 'Back to the profile’s lighting'] },
  ]],
  ['Calls and streaming', [
    { name: 'Sound for calls', icon: 'mic', about: 'Mute the microphone and switch speakers and microphones, whatever app you call with.',
      keys: ['Microphone on / off', { show: 'mic' }, 'Next microphone', 'Next speakers', 'Volume down', 'Volume up'] },
    { name: 'Microsoft Teams', icon: 'people', about: 'Mute, camera, raise your hand, share and leave, even with Teams behind other windows.',
      keys: [inApp('ms-teams', 'Mute', 'Mute', 'mic-off', 'ctrl+shift+m'), inApp('ms-teams', 'Camera', 'Camera', 'video', 'ctrl+shift+o'),
        inApp('ms-teams', 'Raise hand', 'Hand', 'flag', 'ctrl+shift+k'), inApp('ms-teams', 'Share', 'Share', 'share', 'ctrl+shift+e'),
        { ...inApp('ms-teams', 'Leave', 'Leave', 'phone', 'ctrl+shift+h'), color: '#7F1D1D' }] },
    { name: 'Zoom', icon: 'video', about: 'Mute, camera, raise your hand, share and leave, even with Zoom behind other windows.',
      keys: [inApp('zoom', 'Mute', 'Mute', 'mic-off', 'alt+a'), inApp('zoom', 'Camera', 'Camera', 'video', 'alt+v'),
        inApp('zoom', 'Raise hand', 'Hand', 'flag', 'alt+y'), inApp('zoom', 'Share', 'Share', 'share', 'alt+s'),
        { ...inApp('zoom', 'Leave', 'Leave', 'phone', 'alt+q'), color: '#7F1D1D' }] },
    { name: 'Streaming with OBS', icon: 'stream', about: 'Go live, record, save a replay and run studio mode. The keys show what’s on.', needs: 'obs',
      keys: [{ name: 'Stream', label: 'Stream', icon: 'stream', action: { obs: 'stream' } }, { name: 'Record', label: 'Record', icon: 'record', action: { obs: 'record' } },
        { name: 'Pause recording', label: 'Pause', icon: 'pause', action: { obs: 'pause' } }, { name: 'Save the replay buffer', label: 'Replay', icon: 'save', action: { obs: 'replay' } },
        { name: 'Studio mode', label: 'Studio', icon: 'camera', action: { obs: 'studio_mode' } }, { name: 'Put the preview on air', label: 'On air', icon: 'forward', action: { obs: 'transition' } }] },
    { name: 'Streaming with Streamlabs Desktop', icon: 'stream', about: 'Go live, record and save a replay. The keys show what’s on.', needs: 'streamlabs',
      keys: [{ name: 'Stream', label: 'Stream', icon: 'stream', action: { streamlabs: 'stream' } }, { name: 'Record', label: 'Record', icon: 'record', action: { streamlabs: 'record' } },
        { name: 'Save the replay buffer', label: 'Replay', icon: 'save', action: { streamlabs: 'replay' } }, { name: 'Studio mode', label: 'Studio', icon: 'camera', action: { streamlabs: 'studio_mode' } }] },
    { name: 'Your Twitch channel', icon: 'video', about: 'Clip and mark the good moments, put off an ad and calm the chat.', needs: 'twitch',
      keys: [{ name: 'Make a clip', label: 'Clip', icon: 'video', action: { twitch: 'clip' } }, { name: 'Mark this moment', label: 'Marker', icon: 'flag', action: { twitch: 'marker' } },
        { name: 'Put off the next ad', label: 'Snooze ad', icon: 'stopwatch', action: { twitch: 'snooze_ad' } }, { name: 'Slow chat on or off', label: 'Slow chat', icon: 'chat', action: { twitch: 'slow_chat' } },
        { name: 'Shield mode on or off', label: 'Shield', icon: 'lock', action: { twitch: 'shield' } }] },
    { name: 'Discord calls', icon: 'headphones', about: 'Mute, deafen and leave, whatever is in front. The keys show what’s on.', needs: 'discord',
      keys: [{ name: 'Mute or unmute', label: 'Mute', icon: 'mic-off', action: { discord: 'mute' } }, { name: 'Deafen or hear again', label: 'Deafen', icon: 'headphones', action: { discord: 'deafen' } },
        { name: 'Push to talk on or off', label: 'Push to talk', icon: 'mic', action: { discord: 'push_to_talk' } },
        { name: 'Leave the voice channel', label: 'Leave', icon: 'phone', color: '#7F1D1D', action: { discord: 'leave' } }] },
  ]],
  ['Work', [
    { name: 'Claude Code sessions', icon: 'robot', about: 'See from across the desk which session is working, done or needs you. Press a key to go to it.', needs: 'claude',
      keys: [1, 2, 3, 4].map((session) => ({ show: 'claude', session, action: { claude: 'open' } })) },
    { name: 'Edit text', icon: 'edit', about: 'Undo, copy, paste, find and save, in any app.',
      keys: ['Undo', 'Redo', 'Cut', 'Copy', 'Paste', { name: 'Select all', label: 'All', icon: 'check', action: { keys: 'ctrl+a' } },
        { name: 'Find', label: 'Find', icon: 'search', action: { keys: 'ctrl+f' } }, { name: 'Save', label: 'Save', icon: 'save', action: { keys: 'ctrl+s' } }] },
    { name: 'Web browsing', icon: 'web', about: 'Tabs, back and forward, reload and find, in any browser.',
      keys: [{ name: 'Back', label: 'Back', icon: 'back', action: { keys: 'alt+left' } }, { name: 'Forward', label: 'Forward', icon: 'forward', action: { keys: 'alt+right' } },
        { name: 'Reload', label: 'Reload', icon: 'refresh', action: { keys: 'f5' } }, { name: 'New tab', label: 'New tab', icon: 'add', action: { keys: 'ctrl+t' } },
        { name: 'Close tab', label: 'Close', icon: 'close', action: { keys: 'ctrl+w' } }, { name: 'Reopen tab', label: 'Reopen', icon: 'undo', action: { keys: 'ctrl+shift+t' } },
        { name: 'Find', label: 'Find', icon: 'search', action: { keys: 'ctrl+f' } }] },
    { name: 'Windows shortcuts', icon: 'window', about: 'Screenshot, desktop, files, clipboard history, emoji and lock.', os: 'windows',
      keys: ['Screenshot', 'Show desktop', 'File Explorer', { name: 'All windows', label: 'Windows', icon: 'window', action: { keys: 'win+tab' } },
        { name: 'Clipboard history', label: 'Clipboard', icon: 'paste', action: { keys: 'win+v' } }, { name: 'Emoji', label: 'Emoji', icon: 'heart', action: { keys: 'win+.' } },
        'Task Manager', 'Lock the PC'] },
  ]],
  ['Menus for the dial', [
    { name: 'Media menu', icon: 'play', about: 'Turn to choose play, skip, mute or the next speakers, and press.',
      dial: ['Play / pause', 'Next track', 'Previous track', 'Mute', 'Microphone on / off', 'Next speakers'] },
    { name: 'Profile menu', icon: 'home', about: 'Turn to a profile and press to switch to it.', dial: 'profiles' },
    { name: 'Tools menu', icon: 'settings', about: 'Screenshot, desktop, files, timer and lock, on one control.', os: 'windows',
      dial: ['Screenshot', 'Show desktop', 'File Explorer', 'Timer', 'Task Manager', 'Lock the PC'] },
  ]],
];

/** An idea's actions, whole: those named are looked up in the list. */
function ideaItems(list) {
  if (list === 'profiles') return S.doc.profiles.map((p) => ({ name: p.name, icon: p.icon || 'forward', action: { profile: p.name } }));
  const named = (name) => libraryGroups().flatMap(([, items]) => items).find((a) => a.name === name && a.mine === undefined);
  return (list || []).map((a) => (typeof a === 'string' ? named(a) : a)).filter(Boolean);
}

/**
 * Put an idea on the hub: its keys on this page's empty keys, or on a page of their own when
 * they don't fit; `fresh` makes a profile for it. A menu takes the dial.
 */
function addIdea(idea, fresh = false) {
  const items = ideaItems(idea.keys);
  const free = (n) => Array.from({ length: 15 }, (_, i) => i).filter((i) => !keyHas(keyOf(P(), i, n)));
  let room = free(curPage());
  const onNewPage = !fresh && items.length > room.length;
  if (onNewPage && pageCount(P()) >= MAX_PAGES) { toast('This profile’s pages are full. Add the idea to another profile.'); return; }
  let page = curPage();
  let stuck = false;
  commit((d) => {
    if (fresh) {
      d.profiles.push({ name: uniqueName(tr(idea.name)), ...sameStyle() });
      S.p = d.profiles.length - 1;
      page = 0;
      room = free(0);
    }
    const p = P();
    const last = room[room.length - 1];
    if (onNewPage) {
      if (!p.pages?.length) { p.pages = [p.keys?.length ? { keys: p.keys } : {}]; delete p.keys; }
      const turned = turnsPages(p);
      const from = page;
      p.pages.push({ name: tr(idea.name) });
      page = p.pages.length - 1;
      const next = ideaItems(['Next page'])[0];
      const back = ideaItems(['Previous page'])[0];
      // A way there and back, unless the profile has one.
      if (!turned) {
        if (last !== undefined) p.pages[from].keys = [...(p.pages[from].keys || []).filter((k) => k.key !== last), keyFrom(next, last)];
        p.pages[page].keys = [keyFrom(back, 14)];
        stuck = last === undefined;
      }
      setCurPage(page);
      room = Array.from({ length: 15 }, (_, i) => i);
    }
    items.forEach((a, n) => putKey(p, room[n], keyFrom(a, room[n])));
    if (idea.dial) {
      p.dial ||= {};
      delete p.dial.plugin;
      p.dial.menu = ideaItems(idea.dial).slice(0, MENU_MAX).map(menuLine);
    }
  }, { panel: true });
  S.sel = { t: 'none' };
  if (idea.dial) select({ t: 'dial' });
  const off = idea.needs && !(idea.needs === 'claude' ? S.doc.claude?.enabled : S.doc[idea.needs]);
  if (off) select({ t: 'connections' });
  renderAll();
  showPicked();
  toast(off ? `Added. Turn ${FOLLOWED[idea.needs] || 'Claude Code'} on here to use the keys.`
    : fresh ? `“${P().name}” is a profile of its own now.`
      : idea.dial ? 'The dial has a menu now. Undo (Ctrl+Z) takes it back.'
        : stuck ? `Added page ${page + 1}. Put “Next page” (under Pages in the list) on a key or knob of each page, so the hub can turn to it.`
        : onNewPage ? `Added on page ${page + 1}. Undo (Ctrl+Z) takes it back.` : 'Added on the empty keys. Undo (Ctrl+Z) takes it back.');
}

/** Pick an idea; `fresh` makes a new profile for it. */
async function browseIdeas(fresh = false) {
  await iconList();
  const pad = partOf(P(), 'keypad') || {};
  const suits = (i) => (!i.os || i.os === S.os) && (i.dial !== 'profiles' || S.doc.profiles.length > 1) && !(fresh && i.dial);
  const card = (i, done) => h('button', { class: 'gallery-card', onclick: () => done(i) },
    h('div', { class: 'card-title' }, h('span', { class: 'card-icon gallery-icon' }, iconEl(i.icon)), h('strong', null, i.name)),
    h('p', null, i.about),
    i.dial ? h('p', { class: 'hint' }, 'Takes the place of what the dial does now.')
      : h('div', { class: 'mini-keys idea-keys', 'aria-hidden': 'true' }, ideaItems(i.keys).slice(0, 8).map((a) => miniKey(keyFrom(a, 0), pad))));
  const picked = await modal({
    title: fresh ? 'New profile from an idea' : 'Ideas',
    text: fresh ? 'Pick a set of keys: it becomes a profile of its own.' : 'Pick a set: its keys go on this page’s empty keys, or on a new page when they don’t fit.',
    wide: true,
    buttons: [{ label: 'Close', value: null }],
    body: (done) => h('div', { class: 'gallery-list ideas' }, IDEAS.map(([group, list]) => [group, list.filter(suits)]).filter(([, list]) => list.length)
      .map(([group, list]) => [h('h3', { class: 'gallery-group' }, group), h('div', { class: 'gallery-grid' }, list.map((i) => card(i, done)))])),
  });
  if (picked) addIdea(picked, fresh);
}

/** What action `a` from the list is called on a key: in the language in use, but for the person's
 * own names (a saved action, an app, a profile). */
function labelOf(a) {
  const label = a.label ?? a.name;
  return a.mine !== undefined || a.appIcon || a.action?.profile || a.from ? label : tr(label);
}

/** Key `i` with action `a` from the list on it. */
function keyFrom(a, i) {
  const k = { key: i };
  if (a.plugin) k.plugin = { action: a.plugin, id: newId() };
  else if (a.show) {
    k.show = a.show;
    if (a.action) k.action = clone(a.action);
    if (a.session) k.session = a.session;
  } else {
    k.action = clone(a.action);
    const label = labelOf(a);
    if (label) k.label = label;
    if (a.icon) k.icon = a.icon;
    if (a.appIcon) {
      // A key for an app shows when it's open, and closes it when held.
      k.app_icon = a.appIcon;
      k.running = appName(a.appIcon);
      k.hold = { close: k.running };
    }
    if (a.looks) k.looks = clone(a.looks);
  }
  if (a.color) k.color = a.color;
  return k;
}

/** Action `a` from the list as a line of a dial menu. */
const menuLine = (a) => ({ label: labelOf(a.label ? a : { ...a, label: a.name }).replace(/\s+/g, ' '), ...(a.icon ? { icon: a.icon } : {}), action: freshPlugins(clone(a.action)) });

/** Whether action `a` from the list does nothing until something is filled in. */
function unfinished(a) {
  if (a.saved || a.show || a.plugin) return !!a.plugin;
  const empty = (o) => o === '' || o === 'https://' || (o && typeof o === 'object' && Object.values(o).some(empty));
  return empty(a.action) || empty(a.turn) || empty(a.press);
}

/** Put action `a` from the list on control `sel`, in place of what it did. */
function applyAction(a, sel) {
  const menu = sel.t === 'dial' ? partOf(P(), 'dial')?.menu || [] : [];
  if (menu.length >= MENU_MAX && a.action) { toast(`A dial menu has ${MENU_MAX} lines at most.`); return; }
  if (!fits(a, sel.t)) {
    toast(sel.t === 'wheel' ? 'Scroll wheels only roll: pick something that turns (↻).' : `“${a.name}” can’t go on ${ON_WHAT[sel.t]}.`);
    return;
  }
  if (!a.turn && !a.plugin && !a.show && !menu.length && (sel.t === 'dial' ? partOf(P(), 'dial') : partOf(P(), 'knobs')?.[sel.pos])?.jobs?.length && sel.t !== 'key' && sel.t !== 'wheel') {
    toast('A press goes on to its next job already. Remove its jobs first.');
    return;
  }
  commit(() => {
    const p = P();
    if (sel.t === 'key') {
      if (a.saved && !a.saved.turn && !a.saved.press) { putKey(p, sel.i, { key: sel.i, ...freshPlugins(clone(a.saved)) }); return; }
      putKey(p, sel.i, keyFrom(a, sel.i));
      return;
    }
    let o;
    if (sel.t === 'dial') o = (p.dial ||= {});
    else if (sel.t === 'knob') o = ((p.knobs ||= {})[sel.pos] ||= {});
    else o = ((p.wheels ||= {})[sel.side] ||= {});
    if (sel.t === 'dial' && menu.length) {
      if (a.action && !a.plugin) { o.menu = [...clone(menu), menuLine(a)]; return; }
      // It takes the dial from the menu.
      o.menu = [];
    }
    if (a.plugin) {
      for (const f of ['turn', 'press', 'hold', 'double', 'screen', 'zone', 'menu', 'jobs']) delete o[f];
      o.plugin = { action: a.plugin, id: newId() };
      return;
    }
    delete o.plugin;
    if (a.show && !KEYS_ONLY.includes(a.show)) { o.screen = a.show; if (a.show !== 'clock') delete o.zone; return; }
    if (a.turn) o.turn = clone(a.turn);
    const press = a.press || (a.turn ? null : a.action);
    if (press && sel.t !== 'wheel') o.press = clone(press);
  }, { panel: true });
  // The list stays, for the next one, unless this one wants something filled in.
  select(sel, S.side === 'list' && !unfinished(a) ? 'list' : 'edit');
}

/** The list of actions on the right, to drag onto the hub or click. */
function renderLibrary() {
  const lib = $('#library');
  if (!S.doc) { lib.replaceChildren(); return; }
  if (!lib.querySelector('.lib-head')) {
    const search = h('input', {
      type: 'search', class: 'lib-search', placeholder: 'Search actions', 'aria-label': 'Search actions', spellcheck: 'false',
      oninput: (e) => { S.lib.q = e.target.value; renderLibrary(); },
    });
    lib.replaceChildren(
      h('div', { class: 'lib-head' },
        h('div', { class: 'lib-row' }, h('div', { class: 'lib-find' }, icon('search'), search),
          h('button', { class: 'lib-edit', onclick: () => { S.lib.edit = !S.lib.edit; renderLibrary(); } }, icon('pencil')))),
      h('div', { class: 'lib-list' }),
      h('div', { class: 'lib-foot' }));
  }
  if (!$('#side').dataset.clears) {
    $('#side').dataset.clears = 'yes';
    const lib = $('#side');
    // A key dragged here is cleared.
    lib.addEventListener('dragover', (e) => {
      if (S.drag === null) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'move';
      lib.classList.add('clear-drop');
    });
    lib.addEventListener('dragleave', (e) => { if (!lib.contains(e.relatedTarget)) lib.classList.remove('clear-drop'); });
    lib.addEventListener('drop', (e) => {
      lib.classList.remove('clear-drop');
      const from = S.drag;
      if (!from) return;
      e.preventDefault();
      S.drag = null;
      if (from.profile === P().name) clearKey(from.i, from.page);
    });
  }
  const t = ['key', 'dial', 'knob', 'wheel'].includes(S.sel.t) ? S.sel.t : null;
  const q = S.lib.q.trim().toLowerCase();
  const appsTab = S.lib.tab === 'apps';
  const editing = S.lib.edit;
  const edit = lib.querySelector('.lib-edit');
  edit.classList.toggle('on', editing);
  edit.setAttribute('aria-pressed', String(editing));
  edit.title = tr(editing ? 'Done editing the list' : 'Edit the list: hide or show items, add or remove your own');
  edit.setAttribute('aria-label', edit.title);
  lib.querySelector('.lib-search').placeholder = tr(appsTab ? 'Search apps' : 'Search actions');
  const hidden = new Set(LIB().hidden || []);
  const shown = (a) => editing || !a.id || !hidden.has(a.id);
  const hiddenHere = [...hidden].filter((x) => x.startsWith('app:') === appsTab).length;
  const groups = appsTab
    ? [[null, appItems().filter((a) => shown(a) && (!q || a.name.toLowerCase().includes(q)))]]
    : libraryGroups()
      .map(([g, list]) => [g, list.map((a) => (a.mine === undefined ? { ...a, id: `${g}/${a.name}` } : a))])
      .map(([g, list]) => [g, list.filter((a) => shown(a) && (!q || matches(a, g, q)))])
      .filter(([, list]) => list.length);
  const ctl = (label, ic, fn, cls = '') => h('button', {
    class: `lib-ctl${cls ? ` ${cls}` : ''}`, title: label, 'aria-label': label,
    onclick: (e) => { e.stopPropagation(); fn(); },
  }, icon(ic));
  const ctls = (a) => {
    if (!editing) return null;
    if (a.mine !== undefined) return [ctl(`Rename “${a.name}”`, 'pencil', () => renameSaved(a.mine)), ctl(`Delete “${a.name}”`, 'trash', () => deleteSaved(a.mine), 'danger')];
    if (a.program !== undefined) return [ctl(`Rename “${a.name}”`, 'pencil', () => renameProgram(a.program)), ctl(`Take “${a.name}” off the list`, 'trash', () => removeProgram(a.program), 'danger')];
    if (!a.id) return null;
    return hidden.has(a.id)
      ? ctl(`Show “${a.name}” in the list`, 'eyeOff', () => toggleHidden(a.id), 'off')
      : ctl(`Hide “${a.name}” from the list`, 'eye', () => toggleHidden(a.id));
  };
  const tools = editing ? h('div', { class: 'lib-tools' },
    appsTab
      ? h('button', { class: 'btn small', onclick: addProgram }, icon('plus'), 'Add a program…')
      : h('button', {
        class: 'btn small', onclick: () => saveAsAction(),
        title: 'Saves what the selected key, knob, wheel or dial does as an action of your own',
      }, icon('plus'), 'Save selected as action'),
    hiddenHere ? h('button', { class: 'btn small', onclick: () => showAllHidden(appsTab) }, `Show all (${hiddenHere} hidden)`) : null) : null;
  const item = (a) => h('div', {
    class: `lib-item${t && !fits(a, t) ? ' nope' : ''}${a.id && hidden.has(a.id) ? ' is-hidden' : ''}`, draggable: 'true', tabindex: '0', role: 'button',
    title: `${a.name}${a.from ? ` (${a.from})` : ''}: drag onto the hub${t ? `, or click to put it on the selected ${t === 'key' ? 'key' : t}` : ''}`,
    ondragstart: (e) => {
      S.dragAction = a;
      e.dataTransfer.effectAllowed = 'copy';
      e.dataTransfer.setData('text/plain', a.name);
      markTargets(a);
    },
    ondragend: () => { S.dragAction = null; markTargets(null); },
    onclick: () => {
      if (t) applyAction(a, S.sel);
      else toast('Click a key, knob, wheel or the dial first, or drag this onto one.');
    },
    // Its own buttons, while the list is edited, take care of themselves.
    onkeydown: (e) => { if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); e.currentTarget.click(); } },
  },
  h('span', { class: 'lib-icon' }, a.img ? h('img', { src: a.img, alt: '' }) : (iconEl(a.icon) || a.name[0])),
  h('span', { class: 'lib-name' }, a.mine !== undefined || a.id?.startsWith('app:') ? raw(a.name) : a.name, a.from ? h('small', null, a.from) : null),
  a.turn ? h('span', { class: 'lib-turn', title: 'Turns on a knob, wheel or the dial' }, '↻') : null,
  editing ? h('span', { class: 'lib-ctls' }, ctls(a)) : null);
  const ideas = appsTab || q || editing ? null : h('div', { class: 'lib-ready' },
    h('button', { class: 'lib-ideas', onclick: () => browseIdeas() },
      icon('light'), h('span', null, h('b', null, 'Ideas'), h('small', null, 'Sets of keys'))),
    h('button', { class: 'lib-ideas', onclick: () => browseGallery() },
      icon('grid'), h('span', null, h('b', null, 'Gallery'), h('small', null, 'Whole profiles'))));
  const none = (text) => [h('div', { class: 'lib-none' }, text)];
  const list = lib.querySelector('.lib-list');
  keepFocus(list, () => list.replaceChildren(tools || '', ideas || '', ...(appsTab
    ? (groups[0][1].length ? [h('div', { class: 'lib-apps' }, groups[0][1].map(item))]
      : none(!S.apps ? 'Looking for apps…' : q ? 'No app has that name.' : hiddenHere ? 'Every app is hidden. Click Edit to show them again.' : 'No apps found.'))
    : groups.length ? groups.map(([g, list]) => h('details', {
      class: 'lib-group', open: q || !S.lib.shut.has(g),
      ontoggle: (e) => { if (!q) { if (e.currentTarget.open) S.lib.shut.delete(g); else S.lib.shut.add(g); } },
    }, h('summary', null, icon('chevron'), g, h('span', { class: 'n' }, list.length)), list.map(item)))
      : none(q ? 'No action has that name.' : 'Every action is hidden. Click Edit to show them again.'))));
  lib.querySelector('.lib-foot').textContent = tr(editing
    ? (appsTab
      ? 'The eye hides an app from this list; Show all brings them back. Nothing else changes: keys that open it still do.'
      : 'The eye hides an action from this list. Your own actions are saved from a key, knob, wheel or the dial: select it, then Save selected as action, or right-click a key.')
    : t
    ? `Click an action to put it on the selected ${t === 'key' ? 'key' : t}, or drag it anywhere on the hub. Dimmed ones don’t fit ${ON_WHAT[t]}.`
    : 'Drag an action onto a key, knob, wheel or the dial, or click one on the hub to change it. Drag a key onto another to swap them, or here to clear it.');
}

/* ------------------------------------------------------------------ top bar */

function renderTop() {
  syncTheme();
  syncLanguage().then((changed) => {
    if (!changed) return;
    // What's said at the top too, in the new language.
    if (bannerShows !== 'problem') { bannerShows = null; banner(null); }
    renderAll();
  });
  const p = P();
  const anew = (...kids) => keepFocus($('#profiles'), () => $('#profiles').replaceChildren(...kids));
  anew(h('button', {
    class: 'profile-pick', title: 'Pick the profile to edit (the hub shows it too)', 'aria-haspopup': 'menu',
    onclick: (e) => pickProfileMenu(e.currentTarget),
  }, h('span', { class: 'pp-label' }, 'Profile'), profileIcon(p), h('b', null, p.name ? raw(p.name) : '(no name)'),
  startProfileName() === p.name ? h('span', { class: 'star', title: 'MisterHUB starts in this profile' }, '★') : null, icon('chevron')),
  h('button', {
    class: 'profile-pick profile-more', title: 'Rename, duplicate, export or delete this profile', 'aria-haspopup': 'menu',
    'aria-label': 'Rename, duplicate, export or delete this profile', onclick: (e) => profileMenu(e.currentTarget),
  }, icon('more')),
  h('button', {
    class: 'profile-pick profile-add', title: 'Add a profile: new, from the gallery or from a file', 'aria-haspopup': 'menu',
    onclick: (e) => addProfileMenu(e.currentTarget),
  }, icon('plus'), 'Add', icon('chevron')));
  const d = dirty();
  const waiting = d && problems().length > 0;
  const st = $('#status');
  const stuck = d && (waiting || S.saveFailed);
  st.textContent = tr(!d ? (S.savedNote || '') : waiting ? 'Not saved: fix what’s marked' : stuck ? 'Not saved' : 'Saving…');
  st.className = `status${stuck ? ' dirty' : ''}`;
  // Changes save themselves; the button is there when one couldn't be.
  const had = document.activeElement === $('#save');
  $('#save').hidden = !stuck;
  if (had && !stuck) $('#prefs').focus();
  renderWhy();
  $('#undo').disabled = !S.undo.length;
  $('#redo').disabled = !S.redo.length;
}

/** Why the hub is on the profile it's on, in a few words. */
function whyText() {
  const w = S.why;
  if (!w || !S.onHub) return null;
  return {
    pinned: 'Stays on this profile until you let it go',
    not_following: 'Following apps is off',
    call: 'For the call you’re in',
    app: `Because ${w.app} is in front`,
    picked: 'Picked by you, until you go to another app',
    home: 'The profile for when no app has its own',
  }[w.because] || null;
}
const isPinned = () => S.why?.because === 'pinned';

/** Beside the profile's name: why the hub shows it, and a pin to keep it there. */
function renderWhy() {
  const el = $('#why');
  const text = S.onHub === P()?.name ? whyText() : null;
  el.hidden = !text;
  if (!text) { el.replaceChildren(); return; }
  keepFocus(el, () => el.replaceChildren(
    h('button', {
      class: `icon-btn pin${isPinned() ? ' on' : ''}`, 'aria-pressed': String(isPinned()), 'aria-label': 'Stay on this profile',
      title: isPinned() ? 'The hub stays on this profile: press to follow apps again' : 'Keep the hub on this profile, whatever app is in front',
      onclick: () => pinHub(!isPinned()),
    }, icon('pin')),
    h('span', { class: 'why-text', title: text }, text)));
}

/** Keep the hub on its profile, or let it follow apps again. */
function pinHub(on) {
  MH.call('pin', { on }).catch((e) => toast(`Couldn’t do that: ${e.message || e}`));
}

/** Pick the profile to edit, which the hub then shows. */
function pickProfileMenu(anchor) {
  showMenu(anchor, S.doc.profiles.map((q, i) => [`${q.name || '(no name)'}${startProfileName() === q.name ? '  ★' : ''}${pageCount(q) > 1 ? `  ·  ${pageCount(q)} pages` : ''}${i === S.p ? '\t✓' : ''}`, () => {
    S.hubProfile = null; // chosen here, so a switch on the hub that waited is stale
    if (i !== S.p) { S.p = i; renderAll(); showPicked(); }
  }, i === S.p ? 'current' : '', profileIcon(q, 'menu-icon') || h('span', { class: 'menu-icon' }),
  [q.name ? raw(q.name) : '(no name)', startProfileName() === q.name ? '  ★' : '', pageCount(q) > 1 ? `  ·  ${pageCount(q)} pages` : '']]));
}

/** What can be done to the profile being edited: rename, copy, export, delete. */
function profileMenu(anchor) {
  const p = P();
  const more = S.doc.profiles.length > 1;
  showMenu(anchor, [
    [`Rename “${p.name}”…`, () => renameAsk()],
    [`Duplicate “${p.name}”`, () => newProfile(true)],
    ['Profile settings…', () => select({ t: 'profile' })],
    '-',
    [`Export “${p.name}”…`, () => exportProfiles([baked(p)], p.name)],
    more ? ['Export all profiles…', () => exportProfiles(S.doc.profiles, 'MisterHUB profiles')] : null,
    more ? '-' : null,
    more ? [`Delete “${p.name}”…`, () => deleteProfile(), 'danger'] : null,
  ].filter(Boolean));
}

/** Ways to add a profile: a blank one, one from the gallery, or from a file. */
function addProfileMenu(anchor) {
  showMenu(anchor, [
    ['New profile…', () => newProfile(false)],
    ['New profile from an idea…', () => browseIdeas(true)],
    ['Make a soundboard…', () => soundboardMaker()],
    ['From the gallery…', () => browseGallery()],
    '-',
    ['Import profiles…', () => importProfiles('importProfiles')],
    S.masterHubApp ? ['Import from MasterHUB on this PC', () => importProfiles('importMasterHubApp')] : null,
  ].filter(Boolean));
}

async function renameAsk() {
  const typed = await askText('Rename profile', 'Name', P().name);
  if (typed === null) return;
  const v = typed.trim();
  if (v === P().name) return;
  const problem = nameProblem(v, S.p);
  if (problem) { toast(problem); return; }
  renameProfile(P().name, v);
  renderAll();
}
const startProfileName = () => S.doc.profile ?? S.doc.profiles[0]?.name;

/* ------------------------------------------------------------------ the board */

function present(kind) {
  return !S.devices || S.devices.some((d) => d.kind === kind);
}

/** Whether the board shows modules that aren't plugged in: off unless asked, and remembered. */
function showAway() {
  try { return localStorage.getItem('showAwayModules') === '1'; } catch { return false; }
}
function setShowAway(on) {
  try { localStorage.setItem('showAwayModules', on ? '1' : '0'); } catch { /* not kept */ }
}

/* Where modules sit. The base is a 6 x 4 grid of cells (lying flat, cable at the back). Each
 * connector on it is a hub port, and the daemon reports a module's port chain as its slot ("23").
 * SLOTS gives each connector's spot on the base in cells, measured from the top-left corner; every
 * connector sits a quarter-cell in from a cell's corner. A module's own connector is at `plug`
 * (cells from its top-left corner when upright), so the one rotation that puts its corner on a
 * whole cell is how it is turned. A module may hang over the base's edge (keys in slot 111 do).
 * The same model matches HubDeck's table, which was checked on hardware, wherever the vendor's
 * own layout agrees with itself. */
const GRID = { w: 6, h: 4, pitch: 132, gap: 12, pad: 20 };
const SLOTS = {
  111: [3.75, 0.25], 112: [4.75, 2.25], 113: [5.75, 3.75], 114: [2.25, 3.25],
  121: [0.75, 2.25], 122: [1.75, 3.75], 123: [1.75, 1.75], 124: [1.75, 0.25],
  131: [4.25, 2.25], 132: [5.75, 1.25], 133: [4.25, 3.25], 134: [5.75, 2.25],
  141: [4.25, 0.25], 142: [4.25, 1.25], 143: [5.75, 0.25],
  21: [2.25, 2.25], 22: [3.75, 1.25], 23: [3.75, 2.25], 24: [4.75, 3.75],
  31: [3.75, 1.75], 32: [2.25, 1.25], 33: [2.25, 0.25], 34: [5.75, 1.75],
  41: [2.75, 3.75], 42: [3.75, 3.75], 43: [2.75, 2.25], 44: [1.75, 2.25],
};
/* Two spots the model doesn't explain (the sliders may have a second connector underneath);
 * these are where the vendor's app draws them. */
const FIXED = { 'sliders@31': [0, 2, 0], 'sliders@32': [2, 2, 0] };
const MODULES = {
  keypad: { w: 4, h: 3, plug: [3.75, 1.25], home: [0, 1] },
  dial: { w: 2, h: 2, plug: [1.75, 0.25], home: [4, 2] },
  knobs: { w: 2, h: 2, plug: [1.75, 0.25], home: [4, 0] },
  roller: { w: 4, h: 1, plug: [2.25, 0.25], home: [0, 0] },
  sliders: { w: 4, h: 2, plug: [3.75, 0.25], home: null },
};
const FOOT = 28;

/** A point in an upright w x h module after turning it clockwise by `rot` degrees. */
function turnPoint([x, y], w, h, rot) {
  return { 0: [x, y], 90: [h - y, x], 180: [w - x, h - y], 270: [y, w - x] }[rot];
}

/** {x, y, w, h, rot} in base cells for a module of `kind` plugged into `slot`, or null. */
function placeOnSlot(kind, slot) {
  const m = MODULES[kind];
  if (!m) return null;
  const fixed = FIXED[`${kind}@${slot}`];
  if (fixed) return { x: fixed[0], y: fixed[1], w: m.w, h: m.h, rot: fixed[2] };
  const at = SLOTS[slot];
  if (!at) return null;
  for (const rot of [0, 90, 180, 270]) {
    const [px, py] = turnPoint(m.plug, m.w, m.h, rot);
    const x = at[0] - px;
    const y = at[1] - py;
    if (Math.abs(x - Math.round(x)) < 1e-6 && Math.abs(y - Math.round(y)) < 1e-6) {
      const [w, h] = rot % 180 ? [m.h, m.w] : [m.w, m.h];
      return { x: Math.round(x), y: Math.round(y), w, h, rot };
    }
  }
  return null;
}

/** A rectangle of base cells as seen with the whole base turned clockwise by `t`. */
function turnRect(b, t) {
  const W = GRID.w;
  const H = GRID.h;
  const rot = ((b.rot ?? 0) + t) % 360;
  if (t === 90) return { x: H - b.y - b.h, y: b.x, w: b.h, h: b.w, rot };
  if (t === 180) return { x: W - b.x - b.w, y: H - b.y - b.h, w: b.w, h: b.h, rot };
  if (t === 270) return { x: b.y, y: W - b.x - b.w, w: b.h, h: b.w, rot };
  return { ...b, rot };
}

/** How the board is turned, in degrees. Standing up, the base is drawn a quarter turn
 * anticlockwise from lying flat (as HubDeck found on a real deck). */
function boardTurn() {
  return orientation() === 'vertical' ? 270 : 0;
}

/** Where everything goes on the board, in pixels. Modules take their detected slot, else their
 * usual spot if that is free, else the shelf under the base. */
function layout(kinds) {
  const taken = new Set();
  const cellsOf = (b, f) => { for (let i = b.x; i < b.x + b.w; i++) for (let j = b.y; j < b.y + b.h; j++) if (f(`${i},${j}`)) return true; return false; };
  const free = (b) => !cellsOf(b, (c) => taken.has(c));
  const take = (b) => cellsOf(b, (c) => { taken.add(c); return false; });
  const cells = {};
  for (const kind of kinds) {
    const slot = S.devices?.find((d) => d.kind === kind && d.slot)?.slot;
    const b = slot && placeOnSlot(kind, slot);
    if (b && free(b)) { take(b); cells[kind] = b; }
  }
  for (const kind of kinds) {
    const m = MODULES[kind];
    if (cells[kind] || !m.home) continue;
    const b = { x: m.home[0], y: m.home[1], w: m.w, h: m.h, rot: 0 };
    if (free(b)) { take(b); cells[kind] = b; }
  }

  const t = boardTurn();
  const plateCells = turnRect({ x: 0, y: 0, w: GRID.w, h: GRID.h }, t);
  const seen = Object.fromEntries(Object.entries(cells).map(([k, b]) => [k, turnRect(b, t)]));
  const all = [plateCells, ...Object.values(seen)];
  const minX = Math.min(...all.map((r) => r.x));
  const minY = Math.min(...all.map((r) => r.y));
  const px = (n) => n * GRID.pitch - GRID.gap;
  const plate = {
    left: -minX * GRID.pitch, top: -minY * GRID.pitch, cols: plateCells.w, rows: plateCells.h,
    width: 2 * GRID.pad + px(plateCells.w), height: 2 * GRID.pad + px(plateCells.h) + FOOT,
  };
  const mods = {};
  for (const [kind, r] of Object.entries(seen)) {
    mods[kind] = {
      rot: r.rot, left: GRID.pad + (r.x - minX) * GRID.pitch, top: GRID.pad + (r.y - minY) * GRID.pitch,
      width: px(r.w), height: px(r.h), onBase: true,
    };
  }
  const right = (b) => b.left + b.width;
  const bottom = (b) => b.top + b.height;
  const onBoard = [plate, ...Object.values(mods)];
  let width = Math.max(...onBoard.map(right));
  const shelfTop = Math.max(...onBoard.map(bottom)) + 28;
  let height = shelfTop - 28;
  let x = 0;
  for (const kind of kinds) {
    if (mods[kind]) continue;
    const m = MODULES[kind];
    mods[kind] = { rot: 0, left: x, top: shelfTop, width: px(m.w), height: px(m.h), onBase: false };
    x += px(m.w) + 20;
    width = Math.max(width, right(mods[kind]));
    height = Math.max(height, bottom(mods[kind]));
  }
  // Base cells a module sits on: their slot outlines would show through it.
  const covered = (i, j) => Object.values(seen).some((r) => i >= r.x && i < r.x + r.w && j >= r.y && j < r.y + r.h);
  return { plate, mods, width, height, turn: t, covered };
}

/** The size a module's drawing is made at: upright. Its controls are in the middle of it, as on
 * the real one. */
function uprightBody(kind) {
  const m = MODULES[kind];
  return [m.w * GRID.pitch - GRID.gap, m.h * GRID.pitch - GRID.gap];
}

/** The modules MisterHUB sees, for Advanced. */
function modulesSection() {
  const list = S.devices || [];
  return section('Modules',
    list.length ? h('div', { class: 'module-list' }, list.map((d) => h('div', { class: 'module-row' },
      h('div', { class: 'module-name' }, d.name),
      h('div', { class: 'hint', style: { marginTop: '2px' } }, raw([d.serial ? `Serial ${d.serial}` : null, d.info?.firmware ? `Firmware ${d.info.firmware}` : null, d.info?.about || null].filter(Boolean).map(tr).join(' · '))),
      d.info?.warning ? hint(d.info.warning, true) : null)))
      : hint(S.devices ? 'No modules connected.' : 'Looking for modules…'),
    hint('Firmware and screen sizes are what each module told MisterHUB when it last took it over.'));
}

function card(kind, name, box, body, foot = []) {
  const here = present(kind);
  let inner = body;
  if (box.rot !== undefined) {
    // Draw the module upright, then turn it to how it sits.
    const [uw, uh] = uprightBody(kind);
    inner = h('div', {
      class: `card-turn${box.rot % 180 ? ' sideways' : ''}`,
      style: { width: `${uw}px`, height: `${uh}px`, transform: `translate(-50%, -50%) rotate(${box.rot}deg)`, '--unturn': `${-box.rot}deg` },
    }, body);
  }
  // What a module is can be seen, so its name is only read out, or shown by pointing at one
  // that isn't plugged in.
  const words = here ? name : `${name} · not connected`;
  return h('div', {
    class: `card${here ? '' : ' away'}${box.onBase === false ? ' shelf' : ''}`,
    role: 'group', 'aria-label': words, title: here ? null : words,
    style: { left: `${box.left}px`, top: `${box.top}px`, width: `${box.width}px`, height: `${box.height}px` },
  }, h('div', { class: 'card-body' }, inner), h('div', { class: 'card-foot' }, foot));
}

function footButton(name, title, sel) {
  const on = S.sel.t === sel.t && (sel.m === undefined || S.sel.m === sel.m);
  // Only an icon, to leave the module's room to what's on it. Pointing at it says what it is.
  return h('button', { class: `foot-btn${on ? ' on' : ''}`, title, 'aria-label': title, 'data-foot': name === 'light' ? `light-${sel.m}` : sel.t, onclick: () => pick(sel) },
    icon(name));
}

const isSel = (t, k, v) => S.sel.t === t && (k === undefined || S.sel[k] === v);

function renderStage() {
  if (!S.doc) return;
  noteAt();
  const p = view(P());
  const stage = $('#stage');
  const pad = p.keypad || {};

  const keys = [];
  for (let i = 0; i < 15; i++) {
    const k = keyOf(p, i);
    const bg = k?.color || pad.key_color || '#000000';
    const fg = k?.text_color || pad.text_color || '#FFFFFF';
    const face = !k?.plugin && !liveOf(k?.show) ? faceParts(k) : null;
    // The key scene, this key's part of it, where the key has no picture or color of its own.
    const scene = pad.scene && face && !k?.image && !k?.color
      ? { backgroundImage: cssUrl(pad.scene), backgroundSize: '500% 300%', backgroundPosition: `${(i % 5) * 25}% ${Math.floor(i / 5) * 50}%` }
      : {};
    const bare = !keyHas(k);
    const name = `Key ${i + 1}: ${k?.plugin ? describeAction(k) : !k?.action && liveOf(k?.show) ? shows(liveOf(k.show)[1]) : describeAction(k?.action)}${keyHas(k) && inheritedFrom(k) ? ` (from “${inheritedFrom(k)}”)` : ''}`;
    keys.push(h('button', {
      class: `key${face ? face.cls : ''}${bare ? ' bare' : ''}${isSel('key', 'i', i) ? ' sel-ring' : ''}${S.held.has(i) ? ' pressed' : ''}${keyHas(k) && inheritedFrom(k) ? ' inherited' : ''}`,
      'data-key': i,
      'data-from': keyHas(k) ? inheritedFrom(k) || null : null,
      style: { backgroundColor: bg, color: fg, backgroundImage: k?.image ? cssUrl(k.image) : null, ...(face?.style || {}), ...scene },
      title: name, 'aria-label': name, 'aria-pressed': String(isSel('key', 'i', i)),
      onclick: () => pick({ t: 'key', i }),
      oncontextmenu: (e) => { e.preventDefault(); select({ t: 'key', i }); keyMenu(i, { left: e.clientX, bottom: e.clientY }); },
      draggable: 'true',
      ondragstart: (e) => { S.drag = { i, page: curPage(), profile: P().name }; e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', `key ${i + 1}`); },
      ondragend: () => { S.drag = null; document.querySelectorAll('.key.drop').forEach((el) => el.classList.remove('drop')); },
      ondragover: (e) => { if (S.drag && !(S.drag.i === i && S.drag.page === curPage())) { e.preventDefault(); e.currentTarget.classList.add('drop'); } },
      ondragleave: (e) => e.currentTarget.classList.remove('drop'),
      ondrop: (e) => { e.preventDefault(); const from = S.drag; S.drag = null; if (from) dropKey(from, i); },
    }, h('span', { class: 'num' }, i + 1), k?.plugin ? pluginKeyFace(k.plugin) : liveOf(k?.show)
      ? h('span', { class: `label live${liveNow(liveOf(k.show)[0], false, liveOfWhat(k), liveLabel(k), minutesOf(k.action)).dim ? ' dim' : ''}`, 'data-live': liveOf(k.show)[0], 'data-zone': liveOfWhat(k) || null, 'data-label': liveLabel(k) || null, 'data-starts': minutesOf(k.action) }, liveKeyKids(liveOf(k.show)[0], liveOfWhat(k), liveLabel(k), minutesOf(k.action)))
      : face.kids, k?.plugin ? null : pic(`key:${i}`, () => keyAsk(k, pad, { css: KEY_PX * (S.boardScale || 1), at: i }))));
  }
  const sliders = present('sliders') && S.devices !== null || p.lighting?.sliders || S.doc.lighting?.sliders
    || Object.keys(p.faders || {}).length > 0;
  // Modules that aren't plugged in stay out of the way, unless asked for (to set them up ahead),
  // or nothing is plugged in at all.
  const kinds = ['keypad', 'dial', 'knobs', 'roller', ...(sliders ? ['sliders'] : [])];
  const away = kinds.filter((k) => !present(k));
  const hideAway = away.length > 0 && !showAway() && S.devices.some((d) => MODULES[d.kind]);
  const L = layout(hideAway ? kinds.filter(present) : kinds);
  const at = L.mods;

  const keypad = at.keypad && card('keypad', '15-key LCD pad', at.keypad,
    h('div', { class: 'keypad-screen', style: { backgroundImage: pad.screen ? cssUrl(pad.screen) : null } }, keys),
    footButton('gear', 'Keypad screen and colors', { t: 'keypad' }));

  const dial = p.dial || {};
  let dialFace;
  const dialMenu = dial.plugin || !dial.menu?.length ? null : dial.menu;
  const dialLive = dial.plugin || dialMenu ? null : liveOf(dial.screen);
  const dialPlugin = dial.plugin ? pluginAction(dial.plugin.action) : null;
  if (dial.plugin) {
    dialFace = [dialPlugin?.action.icon ? h('img', { class: 'dial-icon', src: dialPlugin.action.icon, alt: '' }) : null,
      h('div', { class: 'vol' }, h('small', null, dialPlugin?.action.name || 'Plugin missing'))];
  } else if (dialMenu) {
    dialFace = dialMenuFace(dialMenu);
  } else if (dialLive) {
    dialFace = h('div', { class: 'dial-live', 'data-live-dial': dialLive[0], 'data-zone': dial.zone || null, 'data-starts': minutesOf(dial.press) }, liveDialKids(dialLive[0], dial.zone, minutesOf(dial.press)));
  } else if (dial.screen) {
    dialFace = null;
  } else {
    dialFace = h('span', null, 'Its own', h('br'), 'picture');
  }
  const dialCard = at.dial && card('dial', 'Dial', at.dial,
    h('div', {
      class: `dial-ring${isSel('dial') ? ' sel-ring' : ''}${S.down.has('dial') ? ' pressed' : ''}`, 'data-ctl': 'dial',
      style: { '--turn': `${S.turned.dial || 0}deg` },
      ...asButton('Dial', isSel('dial')), onclick: () => pick({ t: 'dial' }),
    }, h('div', {
      class: 'dial-screen',
      style: { backgroundImage: dial.screen && !dialLive && !dialMenu && !dial.plugin ? cssUrl(dial.screen) : null },
    }, dialFace, dialMenu || dialLive ? pic('dial', () => dialAsk(dial, pad, DIAL_PX * (S.boardScale || 1))) : null)),
    footButton('gear', 'Dial settings', { t: 'dial' }));

  const knobLight = lightFor(p, 'knobs');
  const knobPos = { middle: [87, 38], left: [34, 136], right: [140, 136] };
  // A knob's name goes under it as the board shows it: on a module turned on its side, that's
  // beside it.
  const nameAt = { 90: [50, 0], 180: [0, -50], 270: [-50, 0] }[at.knobs?.rot] || [0, 50];
  const knobs = Object.entries(knobPos).map(([pos, [x, y]]) => {
    const look = ledLook(knobLight, p.knobs?.[pos]?.color);
    return [
      h('div', {
        class: `knob${isSel('knob', 'pos', pos) ? ' sel-ring' : ''}${S.down.has(`knob:${pos}`) ? ' pressed' : ''}`,
        'data-ctl': `knob:${pos}`,
        style: { left: `${x}px`, top: `${y}px`, '--turn': `${S.turned[`knob:${pos}`] || 0}deg` },
        ...asButton(KNOBS[pos], isSel('knob', 'pos', pos)), onclick: () => pick({ t: 'knob', pos }),
      }, lit(look, 'round')),
      h('div', { class: 'knob-name', title: KNOBS[pos], style: { left: `${x + 39 + nameAt[0]}px`, top: `${y + 39 + nameAt[1]}px` } },
        turnLabel(p.knobs?.[pos]) || pos[0].toUpperCase() + pos.slice(1)),
    ];
  });
  const knobsCard = at.knobs && card('knobs', 'Knobs', at.knobs, knobs,
    footButton('light', 'Knob lighting', { t: 'lighting', m: 'knobs' }));

  const wheels = [['left', 22, 246], ['right', 270, 494]].map(([side, a, b]) => h('div', {
    class: `wheel${isSel('wheel', 'side', side) ? ' sel-ring' : ''}`, 'data-ctl': `wheel:${side}`,
    style: { left: `${a}px`, width: `${b - a}px` },
    ...asButton(WHEELS[side], isSel('wheel', 'side', side)), onclick: () => pick({ t: 'wheel', side }),
  }, h('span', null, turnLabel(p.wheels?.[side]) || (side === 'left' ? 'Left' : 'Right'))));
  const rollerCard = at.roller && card('roller', 'Scroll wheels', at.roller, wheels);

  const plate = L.plate;
  const baseLook = ledLook(lightFor(p, 'base'), null);
  // The connectors no module covers, with their gold contacts.
  const sockets = Object.values(SLOTS).map(([sx, sy]) => turnPoint([sx, sy], GRID.w, GRID.h, L.turn))
    .filter(([x, y]) => !L.covered(Math.floor(x), Math.floor(y)))
    .map(([x, y]) => h('i', { class: 'socket', style: { left: `${GRID.pad + x * GRID.pitch - GRID.gap / 2}px`, top: `${GRID.pad + y * GRID.pitch - GRID.gap / 2}px` } }));
  const baseCard = card('base', 'Base', plate,
    sockets, [footButton('gear', 'Base settings', { t: 'base' }), footButton('light', 'Base lighting', { t: 'lighting', m: 'base' })]);
  baseCard.classList.add('plate');
  baseCard.classList.toggle('sel-ring', isSel('base'));
  // Its light runs all round the edge, and falls on what the hub stands on.
  baseCard.prepend(lit(baseLook, 'edge'));
  let slidersCard = null;
  if (at.sliders) {
    const light = lightFor(p, 'sliders');
    const [sw] = uprightBody('sliders');
    slidersCard = card('sliders', 'Faders', at.sliders,
      FADERS.map((n, i) => {
        const look = ledLook(light, p.faders?.[n]?.color);
        return h('div', {
          // Not a data-ctl: actions aren't dropped on a fader, it sets a level.
          class: `fader${isSel('fader', 'n', n) ? ' sel-ring' : ''}`, 'data-fader': n,
          style: { left: `${sw / 2 - 40 + (i - 2) * 88}px` },
          ...asButton(faderTitle(n), isSel('fader', 'n', n)), onclick: () => pick({ t: 'fader', n }),
        },
        h('div', { class: 'track', style: { '--down': faderDown(i) } }, lit(look), h('b')),
        h('div', { class: 'fader-name' }, faderLabel(p.faders?.[n]) || String(n)));
      }),
      footButton('light', 'Fader lighting', { t: 'lighting', m: 'sliders' }));
  }

  const parts = [keypad, dialCard, knobsCard, rollerCard, slidersCard].filter(Boolean);
  // Standing up, MisterHUB turns key and dial pictures to read upright: so does the board.
  const board = h('div', {
    class: 'board',
    style: { width: `${L.width}px`, height: `${L.height}px`, '--upright': `${(360 - L.turn) % 360}deg` },
  }, h('div', { class: 'pool', style: { left: `${plate.left}px`, top: `${plate.top}px`, width: `${plate.width}px`, height: `${plate.height}px` } }, lit(baseLook)), baseCard, parts);
  const off = Object.values(at).some((b) => !b.onBase);
  const awayToggle = away.length && S.devices.some((d) => MODULES[d.kind]) ? h('button', {
    class: 'btn small', onclick: () => { setShowAway(hideAway); renderStage(); },
  }, hideAway ? 'Show unplugged modules' : 'Hide unplugged modules') : null;
  // Nothing plugged in, or nothing found: what to look at.
  const none = S.devices && !S.devices.length ? h('div', { class: 'stage-hint' }, h('div', { class: 'no-hub', role: 'status' },
    h('b', null, 'Your hub isn’t connected.'),
    'Check its USB cable at both ends, and plug it straight into the PC rather than into a USB hub or a monitor. You can set everything up here meanwhile.')) : null;
  // How to use it is said under the hub and under the list, so here only what's special.
  if (S.sel.t === 'lighting') {
    // Beside the Lighting page it only shows the lights, and which of them are being set.
    [keypad, dialCard, rollerCard].forEach((c) => { if (c) c.inert = true; });
    keepFocus(stage, () => stage.replaceChildren(board));
    fitBoard();
    fitLabels(stage);
    return;
  }
  keepFocus(stage, () => stage.replaceChildren(board, pageTabs(), ...(none ? [none] : off || awayToggle ? [h('div', { class: 'stage-hint' },
    off ? 'Modules below the base aren’t plugged into it.' : null,
    off && awayToggle ? ' ' : null, awayToggle)] : [])));
  fitBoard();
  fitLabels(stage);
  markProblems();
  stage.querySelector('.page-tabs .on')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

/** The dial's screen with its menu on the first line, as the hub draws it (render.rs). */
function dialMenuFace(menu) {
  const [first, next] = menu;
  return h('div', { class: 'dial-menu' },
    menu.map((_, i) => h('i', { class: i ? '' : 'on', style: { '--at': `${(360 * i) / menu.length}deg` } })),
    first.icon ? iconEl(first.icon) : null,
    h('b', null, raw(first.label || '')),
    next ? h('small', null, raw(next.label || '')) : null);
}

/* ------------------------------------------------------------------ pages */

/** Tabs for the profile's pages of keys, and + to add one. */
function pageTabs() {
  const p = P();
  const count = pageCount(p);
  const now = curPage();
  const tabs = count > 1 ? p.pages.map((pg, n) => h('button', {
    class: n === now ? 'on' : null, role: 'tab', 'aria-selected': String(n === now),
    title: `Page ${n + 1}${pg.name ? `: ${pg.name}` : ''}. Right-click to rename, move or delete it.`,
    onclick: () => openPage(n),
    ondblclick: () => renamePage(n),
    oncontextmenu: (e) => { e.preventDefault(); openPage(n); pageMenu(n, { left: e.clientX, bottom: e.clientY }); },
    // Dragging a key onto a tab opens that page, to drop it there.
    ondragover: () => { if (S.drag && n !== curPage()) openPage(n); },
  }, h('b', null, n + 1), pg.name ? raw(` ${pg.name}`) : '')) : [];
  // Many pages scroll, the wheel too, beside the button that adds one.
  const list = h('div', { class: 'pages', onwheel: (e) => { e.currentTarget.scrollLeft += e.deltaY || e.deltaX; } }, tabs);
  return oneStop(h('div', { class: 'page-tabs', role: 'tablist', 'aria-label': 'Pages of keys' }, tabs.length ? list : null,
    h('button', { class: 'add', title: 'Add a page of keys to this profile', onclick: () => addPage() },
      count > 1 ? '+' : '+ Page')));
}

function openPage(n) {
  if (n === curPage()) return;
  setCurPage(n);
  renderAll();
  showPicked();
}

/** Whether a key, knob or the dial of `p` (or its base) turns the page. */
function turnsPages(p) {
  const has = (o) => JSON.stringify(o || {}).includes('"page"');
  return chainOf(p).some((q) => has(q.keys) || has(q.pages) || has(q.knobs) || has(q.dial));
}

function addPage() {
  if (pageCount(P()) >= MAX_PAGES) { toast(`A profile can have ${MAX_PAGES} pages at most.`); return; }
  const name = P().name;
  commit(() => {
    const p = P();
    if (!p.pages?.length) {
      p.pages = [p.keys?.length ? { keys: p.keys } : {}];
      delete p.keys;
    }
    p.pages.push({});
  }, { panel: true });
  setCurPage(P().pages.length - 1);
  renderAll();
  showPicked();
  toast(turnsPages(P())
    ? `Added page ${curPage() + 1} to “${name}”.`
    : `Added page ${curPage() + 1}. Put “Next page” (under Pages in the list) on a key or knob of each page, so the hub can turn to it.`);
}

async function renamePage(n) {
  const pg = P().pages?.[n];
  if (!pg) return;
  const typed = await askText(`Name page ${n + 1}`, 'Name (only Settings shows it)', pg.name || '');
  if (typed === null) return;
  commit(() => setOrDel(P().pages[n], 'name', typed.trim() || undefined), { panel: true });
}

function movePage(n, by) {
  const to = n + by;
  commit(() => {
    const pages = P().pages;
    [pages[n], pages[to]] = [pages[to], pages[n]];
  }, { panel: true });
  setCurPage(to);
  renderAll();
  showPicked();
}

function duplicatePage(n) {
  commit(() => { const pages = P().pages; pages.splice(n + 1, 0, clone(pages[n])); }, { panel: true });
  setCurPage(n + 1);
  renderAll();
  showPicked();
}

async function deletePage(n) {
  const p = P();
  if ((p.pages?.[n]?.keys || []).some(keyHas)) {
    const ok = await modal({
      title: `Delete page ${n + 1}?`,
      text: 'Its keys go with it. Undo (Ctrl+Z) brings it back while this window is open.',
      buttons: [{ label: 'Cancel', value: false }, { label: 'Delete', value: true, kind: 'danger' }],
    });
    if (!ok) return;
  }
  commit(() => {
    const q = P();
    q.pages.splice(n, 1);
    // Down to one page: its keys go back under `keys`.
    if (q.pages.length === 1) {
      const only = q.pages[0];
      delete q.pages;
      if (only.keys?.length) q.keys = only.keys;
    }
  }, { panel: true });
  setCurPage(Math.max(0, n - 1));
  renderAll();
  showPicked();
}

function pageMenu(n, anchor) {
  const count = pageCount(P());
  showMenu(anchor, [
    ['Rename…', () => renamePage(n)],
    n > 0 ? ['Move left', () => movePage(n, -1)] : null,
    n < count - 1 ? ['Move right', () => movePage(n, 1)] : null,
    count < 10 ? ['Duplicate', () => duplicatePage(n)] : null,
    '-',
    ['Delete page…', () => deletePage(n), 'danger'],
  ].filter(Boolean));
}

/**
 * Shrink the labels under (or over) icons to one line that fits the key, as the hub draws
 * them, rather than letting a long word break in two.
 */
function fitLabels(root) {
  requestAnimationFrame(() => {
    for (const el of root.querySelectorAll('.key.face.has-icon:not(.pos-middle) .label')) {
      el.style.fontSize = '';
      const room = el.parentElement.clientWidth * 0.84;
      let px = parseFloat(getComputedStyle(el).fontSize);
      const least = px * 0.45;
      while (el.scrollWidth > room && px > least) {
        px -= 0.5;
        el.style.fontSize = `${px}px`;
      }
    }
  });
}

/** The control a board element stands for, or null. */
function targetOf(el) {
  const k = el?.closest?.('[data-key]');
  if (k) return { t: 'key', i: Number(k.dataset.key) };
  const c = el?.closest?.('[data-ctl]');
  if (!c) return null;
  const [t, x] = c.dataset.ctl.split(':');
  if (t === 'dial') return { t };
  return t === 'knob' ? { t, pos: x } : { t: 'wheel', side: x };
}
const targetEl = (el) => el?.closest?.('[data-key], [data-ctl]');

/** Light up where the action being dragged can go. */
function markTargets(a) {
  document.querySelectorAll('#stage [data-key], #stage [data-ctl]').forEach((el) => {
    const tg = targetOf(el);
    el.classList.toggle('can-drop', !!a && !!tg && fits(a, tg.t));
    if (!a) el.classList.remove('drop');
  });
}

{
  // Actions dragged from the list onto the hub.
  const stage = $('#stage');
  stage.addEventListener('dragover', (e) => {
    const a = S.dragAction;
    const tg = targetOf(e.target);
    if (hasFiles(e)) {
      // Files from a folder: onto a key, or sounds anywhere for the first empty ones.
      e.preventDefault();
      e.dataTransfer.dropEffect = 'copy';
      const el = tg?.t === 'key' ? targetEl(e.target) : null;
      document.querySelectorAll('#stage .drop').forEach((x) => { if (x !== el) x.classList.remove('drop'); });
      el?.classList.add('drop');
      return;
    }
    if (!a || !tg || !fits(a, tg.t)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'copy';
    const el = targetEl(e.target);
    document.querySelectorAll('#stage .drop').forEach((x) => { if (x !== el) x.classList.remove('drop'); });
    el.classList.add('drop');
  });
  stage.addEventListener('dragleave', (e) => {
    const el = targetEl(e.target);
    if (el && !el.contains(e.relatedTarget)) el.classList.remove('drop');
  });
  // Any other place does nothing with files, rather than open them.
  for (const what of ['dragover', 'drop']) {
    document.addEventListener(what, (e) => {
      if (!hasFiles(e) || e.defaultPrevented) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'none';
    });
  }
  stage.addEventListener('drop', (e) => {
    const a = S.dragAction;
    const tg = targetOf(e.target);
    if (hasFiles(e)) {
      e.preventDefault();
      document.querySelectorAll('#stage .drop').forEach((x) => x.classList.remove('drop'));
      dropFiles(droppedFiles(e.dataTransfer), tg?.t === 'key' ? tg.i : null);
      return;
    }
    if (!a || !tg) return;
    e.preventDefault();
    S.dragAction = null;
    markTargets(null);
    applyAction(a, tg);
  });
}

/** How large a key and the dial's screen are on the board, before it's scaled (app.css). */
const KEY_PX = 72;
const DIAL_PX = 148;

function fitBoard() {
  const stage = $('#stage');
  const board = stage.querySelector('.board');
  if (!board) return;
  const bw = parseFloat(board.style.width) || 820;
  const bh = parseFloat(board.style.height) || 608;
  // Between the buttons along the top and the hint along the bottom, clear of both.
  const top = Math.max(0, ...[...stage.querySelectorAll('.page-tabs')].map((el) => el.offsetTop + el.offsetHeight)) + 12;
  const tip = stage.querySelector('.stage-hint');
  const bottom = (tip ? stage.clientHeight - tip.offsetTop : 0) + 10;
  const room = Math.max(stage.clientHeight - top - bottom, 1);
  const s = Math.min((stage.clientWidth - 48) / bw, room / bh, 1.35);
  board.style.top = `${top + room / 2}px`;
  board.style.transform = `translate(-50%, -50%) scale(${Math.max(s, 0.15)})`;
  // Names and buttons on it grow as it shrinks, to stay readable (app.css).
  board.style.setProperty('--s', Math.max(s, 0.15).toFixed(3));
  // The pictures follow once it stops changing.
  const settled = S.boardScale ? 150 : 0;
  S.boardScale = Math.max(s, 0.15);
  clearTimeout(fitBoard.later);
  fitBoard.later = setTimeout(() => stage.querySelectorAll('img.pic').forEach(showPic), settled);
}
window.addEventListener('resize', fitBoard);
// The stage also changes size when a message appears or goes, or the panel is dragged.
new ResizeObserver(() => fitBoard()).observe($('#stage'));

/** Select a control on the hub; clicked again, it lets go. */
function pick(sel) {
  if (S.sel.t === 'lighting') {
    // On the Lighting page a click on the hub says which lights are being set.
    const m = sel.m || { base: 'base', knob: 'knobs', fader: 'sliders' }[sel.t];
    if (m) select({ t: 'lighting', m });
    return;
  }
  const same = Object.keys({ ...S.sel, ...sel }).every((k) => S.sel[k] === sel[k]);
  // An empty key wants an action first.
  select(same ? { t: 'none' } : sel, !same && sel.t === 'key' && !keyHas(keyOf(P(), sel.i)) ? 'list' : 'edit');
}

/** Select `sel`, with its settings beside the hub or (`side` 'list') the actions. */
function select(sel, side = 'edit') {
  if (sel.t === 'lighting' && sel.m) S.lightModule = sel.m;
  S.side = sel.t === 'none' ? 'list' : side;
  S.find = '';
  const was = S.sel;
  const inPanel = $('#panel').contains(document.activeElement);
  if (isSheet(sel) && !isSheet(was)) S.sheetFrom = focusBack();
  if (sel.t === 'connections' && was.t !== 'connections') S.claudeAsked = false;
  S.sel = sel;
  stopRecording();
  renderStage();
  renderPanel(true);
  renderLibrary();
  // Into Settings and back out, the keyboard comes along.
  if (isSheet(sel) && !isSheet(was)) $('#panel .sheet-tabs .on').focus({ preventScroll: true });
  else if (sel.t === 'none' && isSheet(was)) { S.sheetFrom?.(); S.sheetFrom = null; }
  else if (sel.t === 'none' && inPanel) $(`#stage [data-${was.t === 'key' ? `key="${was.i}"` : was.t === 'fader' ? `fader="${was.n}"` : ['keypad', 'base'].includes(was.t) ? `foot="${was.t}"` : `ctl="${was.t}${was.pos || was.side ? `:${was.pos || was.side}` : ''}"`}]`)?.focus({ preventScroll: true });
}

/* ------------------------------------------------------------------ panel widgets */

/** Choices take the name of the field or section they're in. */
function nameChoices(el, name) {
  if (name) el.querySelectorAll('[role=radiogroup]:not([aria-label])').forEach((g) => g.setAttribute('aria-label', tr(name)));
  return el;
}
function section(title, ...kids) { return nameChoices(h('div', { class: 'section' }, h('h3', null, title), kids), title); }
function field(label, ...kids) { return nameChoices(h('div', { class: 'field' }, label ? h('label', null, label) : null, kids), label); }
/** `label`, on or off. */
function toggle(label, on, set) {
  return h('button', { class: 'switch', role: 'switch', 'aria-checked': String(!!on), onclick: () => set(!on) }, h('span', null, label), h('i', { 'aria-hidden': 'true' }));
}
function hint(text, bad = false) { return h('div', { class: `hint${bad ? ' bad' : ''}` }, text); }

function seg(options, value, onpick) {
  return oneStop(h('div', { class: 'seg', role: 'radiogroup' }, options.map(([v, label]) => h('button', {
    class: v === value ? 'on' : '', role: 'radio', 'aria-checked': String(v === value),
    onclick: () => { if (v !== value) onpick(v); },
  }, label))));
}

const HEX = /^#?([0-9a-f]{6})$/i;

/** A color that may be left unset, in which case `inherit` shows what applies instead. */
function colorField({ label, value, inherit, set, tag, clearable = true }) {
  const now = value?.toUpperCase();
  const custom = !!now && !PRESETS.includes(now);
  const dot = h('span', { class: 'fill', style: { background: custom ? now : null } });
  const picker = h('input', {
    type: 'color', value: (now || inherit || '#000000').slice(0, 7).toLowerCase(), 'aria-label': `${label || 'Color'}: any color`,
    oninput: (e) => { const v = e.target.value.toUpperCase(); dot.style.background = v; set(v, false, tag); },
    onchange: () => renderPanel(),
  });
  const pick = (on, c) => ({ role: 'radio', 'aria-checked': String(on), class: `sw${on ? ' on' : ''}`, title: c, 'aria-label': c });
  return field(label, oneStop(h('div', { class: 'swatches', role: 'radiogroup', 'aria-label': label },
    clearable ? h('button', {
      ...pick(!now, inherit ? `Default (${inherit.toUpperCase()})` : 'None'),
      class: `sw none${now ? '' : ' on'}`, style: { '--c': inherit || 'transparent' }, onclick: () => set(undefined, true),
    }) : null,
    PRESETS.map((c) => h('button', { ...pick(now === c, c), style: { background: c }, onclick: () => set(c, true) })),
    h('label', { class: `sw custom${custom ? ' on' : ''}`, title: custom ? `${now}: pick another` : 'Any color…' }, dot, picker))));
}
/** 0..100, optionally unset (then `def` applies). */
function levelField({ label, value, def, set, tag, clearable = true }) {
  const shown = value ?? def;
  const num = h('input', {
    type: 'number', min: 0, max: 100, value: shown, 'aria-label': label || 'Brightness',
    onchange: (e) => {
      const v = Math.max(0, Math.min(100, Math.round(Number(e.target.value))));
      if (Number.isNaN(v)) return;
      set(v, true);
    },
  });
  const range = h('input', {
    type: 'range', min: 0, max: 100, value: shown, 'aria-label': label || 'Brightness',
    oninput: (e) => { num.value = e.target.value; wrap.classList.remove('inherit'); set(Number(e.target.value), false, tag); },
    onchange: () => renderPanel(),
  });
  const wrap = h('div', { class: `range${value === undefined ? ' inherit' : ''}` }, range, num,
    clearable && value !== undefined ? h('button', { class: 'icon-btn', title: 'Use the default', 'aria-label': 'Use the default', onclick: () => set(undefined, true) }, icon('x')) : null);
  return field(label, wrap, value === undefined && clearable ? hint(`Default: ${def}`) : null);
}

function imageField({ label, value, set, what = 'image' }) {
  return field(label,
    h('div', { class: 'image-field' },
      h('div', { class: 'thumb', style: { backgroundImage: value && what !== 'font' ? cssUrl(value) : null } }, value && what !== 'font' ? null : icon(what === 'font' ? 'key' : 'image')),
      h('div', { class: 'path' }, value || 'None'),
      h('button', {
        class: 'btn small',
        onclick: async () => {
          const picked = await MH.call(what === 'font' ? 'pickFont' : 'pickImage');
          if (picked) set(picked);
        },
      }, value ? 'Change…' : 'Choose…'),
      value ? h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': 'Remove', onclick: () => set(undefined) }, icon('x')) : null));
}

/** The programs with a window open now, to suggest. */
function loadOpenApps() {
  if (S.openApps) return;
  S.openApps = [];
  MH.call('windows').then((list) => { S.openApps = list || []; if (!busy()) renderPanel(); }).catch(() => {});
}

function actionType(a) {
  if (!a || typeof a !== 'object') return '';
  return [...ACTIONS, ...STEP_ONLY].find(([t]) => t && a[t] !== undefined)?.[0] ?? '';
}

function defaultAction(t) {
  switch (t) {
    case 'keys': return { keys: '' };
    case 'hold_keys': return { hold_keys: '' };
    case 'pin': return { pin: 'toggle' };
    case 'last_profile': return { last_profile: true };
    case 'stopwatch': return { stopwatch: 'start' };
    case 'monitor_input': return { monitor_input: { input: ['dp1', 'hdmi1'] } };
    case 'text': return { text: '' };
    case 'media': return { media: 'play_pause' };
    case 'volume': return { volume: 2 };
    case 'scroll': return { scroll: 1 };
    case 'run': return { run: '' };
    case 'profile': return { profile: S.doc.profiles.find((_, i) => i !== S.p)?.name ?? P().name };
    case 'page': return { page: 'next' };
    case 'lights': return { lights: 'toggle' };
    case 'lighting': return { lighting: { effect: 'static', color: '#FF0000' } };
    case 'sound': return { sound: '' };
    case 'close': return { close: IN_FRONT };
    case 'macro': return { macro: [{ keys: '' }] };
    case 'app_volume': return { app_volume: 2 };
    case 'mic': return { mic: 'mute' };
    case 'output': return { output: 'next' };
    case 'input': return { input: 'next' };
    case 'game_keys': return { game_keys: '' };
    case 'app_keys': return { app_keys: { app: (P().apps || []).map(normalApp).find(Boolean) || '', keys: '' } };
    case 'seek': return { seek: 10 };
    case 'timer': return { timer: 25 };
    case 'brightness': return { brightness: 10 };
    case 'hub_brightness': return { hub_brightness: 10 };
    case 'wait': return { wait: 200 };
    case 'let_go': return { let_go: 'all' };
    case 'obs': return { obs: 'record' };
    case 'streamlabs': return { streamlabs: 'record' };
    case 'twitch': return { twitch: 'clip' };
    case 'discord': return { discord: 'mute' };
    case 'claude': return { claude: 'open' };
    case 'plugin': return { plugin: { action: pluginSteps()[0]?.[1][0].uuid || '', id: newId() } };
    case 'home_assistant': return { home_assistant: { service: 'light.toggle' } };
    case 'midi': return { midi: { note: 60 } };
    case 'by_app': {
      const app = (P().apps || []).map(normalApp).find(Boolean) || 'spotify';
      return { by_app: { [app]: { keys: '' } } };
    }
    default: return undefined;
  }
}

/** Split "a \"b c\" d" the way a command line would. */
function splitArgs(s) {
  const out = [];
  const re = /"([^"]*)"|(\S+)/g;
  let m;
  while ((m = re.exec(s))) out.push(m[1] ?? m[2]);
  return out;
}
const joinArgs = (a) => a.map((x) => (/\s/.test(x) || x === '' ? `"${x}"` : x)).join(' ');

/**
 * Edits one action. `get()` reads it; `set(action, structural)` stores it (undefined clears).
 * `turning` tells the hints that this action runs on a turn.
 */
function actionEditor({ caption, captionIcon, get, set, tag, turning = false, step = false, inner = false, press = false, itself = false }) {
  const a = get();
  /** The action as it is by now: what's typed is stored without drawing the panel again. */
  const now = () => get() || {};
  const t = actionType(a);
  const kids = [];
  const typeSel = h('select', {
    'aria-label': `${caption || 'Step'}: action`,
    onchange: (e) => set(defaultAction(e.target.value), true),
  }, (step ? STEP_ACTIONS : inner && itself ? AUTO_INNER : inner ? INNER_ACTIONS : itself ? AUTO_ACTIONS : ACTIONS).filter(([v]) => v !== 'plugin' || t === 'plugin' || pluginSteps().length).map(([v, label]) => h('option', { value: v, selected: v === t }, label)));
  kids.push(h('div', { class: 'field' }, typeSel));

  if (t === 'keys' || t === 'game_keys' || t === 'hold_keys') {
    const problem = h('div', { class: 'hint bad' }, a[t] ? comboProblem(a[t]) : '');
    const input = h('input', {
      type: 'text', class: 'mono', value: a[t], placeholder: { keys: 'ctrl+shift+m', game_keys: 'shift+f5', hold_keys: step ? 'ctrl' : 'f13' }[t], spellcheck: 'false',
      'aria-label': { keys: 'Shortcut', game_keys: 'Game hotkey', hold_keys: 'Keys to hold' }[t],
      oninput: (e) => { problem.textContent = e.target.value ? tr(comboProblem(e.target.value) || '') : ''; set({ [t]: e.target.value.trim() }, false, tag); },
    });
    const rec = h('button', {
      class: 'btn small', onclick: () => startRecording(input, (combo) => {
        if (combo) set({ [t]: combo }, true);
      }),
    }, 'Record');
    kids.push(h('div', { class: 'field' }, h('div', { class: 'row' }, h('div', { class: 'grow' }, input), rec), problem,
      step || inner || t !== 'keys' ? null : h('div', { class: 'chips' }, ['ctrl+c', 'ctrl+v', 'win+d', 'alt+tab', 'ctrl+shift+esc', 'win+shift+s', 'f13'].map((c) => h('button', {
        class: 'chip', onclick: () => set({ keys: c }, true),
      }, c)))));
    if (t === 'game_keys') kids.push(hint('Pressed the way games read the keyboard, by each key’s place, and held a moment. Use it when a game ignores a keyboard shortcut.'));
    if (t === 'hold_keys') {
      kids.push(hint(step ? 'Down while the next steps run. The keys go up at the end, or at a step that lets go of them.'
        : turning ? 'A turn has no moment of letting go, so the keys are only pressed.'
        : 'Down for as long as you hold the control, for push to talk and games. Set the same keys in the app. One nothing else uses, such as f13, is best.'));
    }
  } else if (t === 'app_keys') {
    const v = a.app_keys || {};
    const problem = h('div', { class: 'hint bad' }, v.keys ? comboProblem(v.keys) : '');
    const store = (keys, app) => set({ app_keys: { app, keys } }, false, tag);
    const appInput = h('input', {
      type: 'text', value: v.app || '', placeholder: 'zoom', spellcheck: 'false', 'aria-label': 'App', list: 'open-apps-keys',
      oninput: (e) => store(keysInput.value.trim(), e.target.value.trim()),
    });
    const keysInput = h('input', {
      type: 'text', class: 'mono', value: v.keys || '', placeholder: 'alt+a', spellcheck: 'false', 'aria-label': 'Shortcut',
      oninput: (e) => { problem.textContent = e.target.value ? tr(comboProblem(e.target.value) || '') : ''; store(e.target.value.trim(), appInput.value.trim()); },
    });
    const rec = h('button', {
      class: 'btn small', onclick: () => startRecording(keysInput, (combo) => {
        if (combo) set({ app_keys: { app: appInput.value.trim(), keys: combo } }, true);
      }),
    }, 'Record');
    kids.push(h('div', { class: 'field' }, appInput,
      h('datalist', { id: 'open-apps-keys' }, (S.openApps || []).map((w) => h('option', { value: w.exe }, w.title)))),
    h('div', { class: 'field' }, h('div', { class: 'row' }, h('div', { class: 'grow' }, keysInput), rec), problem),
    hint('Pressed in this app even while you’re in another: MisterHUB brings its window forward for a moment, presses the keys, and puts your window back. Name the program as in a profile’s apps (zoom, ms-teams).'));
  } else if (t === 'obs') {
    const v = a.obs;
    const kind = obsKind(v);
    const store = (patch, structural = false) => {
      const next = { ...now().obs, ...patch };
      for (const k of Object.keys(next)) if (next[k] === undefined) delete next[k];
      set({ obs: next }, structural, structural ? null : tag);
    };
    /** A name of something in OBS, with those there are as suggestions. */
    const name = (key, label, placeholder, list, { optional = false, then = false } = {}) => h('div', { class: 'field' }, h('input', {
      type: 'text', value: v[key] || '', list: `obs-${key}-list`, placeholder, spellcheck: 'false', 'aria-label': label,
      oninput: (e) => store({ [key]: e.target.value || (optional ? undefined : '') }),
      // The next field's suggestions depend on this one.
      onchange: () => { if (then) renderPanel(); },
    }), h('datalist', { id: `obs-${key}-list` }, (list || []).map((n) => h('option', { value: n }))));
    const L = S.obsLists || {};
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'What OBS does', onchange: (e) => set({ obs: OBS_NEW[e.target.value] || e.target.value }, true),
    }, OBS_DO.map(([k, label]) => h('option', { value: k, selected: k === kind }, label)))));
    if (typeof v === 'object') loadObsLists();
    if (kind === 'scene' || kind === 'preview') kids.push(name(kind, 'Scene', 'Scene name', L.scenes));
    if (kind === 'mute') kids.push(name('mute', 'Source', 'Mic/Aux', L.inputs));
    if (kind === 'source') {
      kids.push(name('scene', 'Scene', 'The scene on air', L.scenes, { optional: true, then: true }),
        name('source', 'Source', 'Source name', v.scene ? obsInside({ scene: v.scene }) : L.inputs));
    }
    if (kind === 'filter') {
      kids.push(name('source', 'Source', 'Source name', [...(L.inputs || []), ...(L.scenes || [])], { then: true }),
        name('filter', 'Filter', 'Filter name', v.source ? obsInside({ source: v.source }) : []));
    }
    if (kind === 'source' || kind === 'filter') {
      const [key, on, off] = kind === 'source' ? ['show', 'Show', 'Hide'] : ['on', 'On', 'Off'];
      kids.push(h('div', { class: 'field' }, seg([['flip', 'Switch'], ['yes', on], ['no', off]], v[key] === undefined ? 'flip' : v[key] ? 'yes' : 'no',
        (x) => store({ [key]: x === 'flip' ? undefined : x === 'yes' }, true))));
    }
    if (kind === 'transition_to') {
      kids.push(name('transition', 'Transition', 'Transition name', L.transitions), field('Duration (ms)', h('input', {
        type: 'number', min: 50, max: 20000, step: 50, value: v.duration ?? '', placeholder: 'As it is', 'aria-label': 'Duration in milliseconds',
        onchange: (e) => { const n = Math.round(Number(e.target.value)); store({ duration: n > 0 ? Math.max(50, Math.min(20000, n)) : undefined }, true); },
      })));
    }
    kids.push(hint(S.doc.obs ? 'Sent to OBS through its WebSocket server.' : 'Turn OBS on under Settings › Connections first.', !S.doc.obs));
  } else if (t === 'streamlabs') {
    const v = a.streamlabs;
    const kind = obsKind(v);
    const store = (patch, structural = false) => {
      const next = { ...now().streamlabs, ...patch };
      for (const k of Object.keys(next)) if (next[k] === undefined) delete next[k];
      set({ streamlabs: next }, structural, structural ? null : tag);
    };
    const name = (key, label, placeholder, list, optional = false) => h('div', { class: 'field' }, h('input', {
      type: 'text', value: v[key] || '', list: `sl-${key}-list`, placeholder, spellcheck: 'false', 'aria-label': label,
      oninput: (e) => store({ [key]: e.target.value || (optional ? undefined : '') }),
      // What's in the scene are the source's suggestions.
      onchange: () => { if (optional) renderPanel(); },
    }), h('datalist', { id: `sl-${key}-list` }, (list || []).map((n) => h('option', { value: n }))));
    const scenes = S.slLists?.scenes || [];
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'What Streamlabs Desktop does', onchange: (e) => set({ streamlabs: OBS_NEW[e.target.value] || e.target.value }, true),
    }, SL_DO.map(([k, label]) => h('option', { value: k, selected: k === kind }, label)))));
    if (typeof v === 'object') loadSlLists();
    if (kind === 'scene') kids.push(name('scene', 'Scene', 'Scene name', scenes.map((s) => s.name)));
    if (kind === 'mute') kids.push(name('mute', 'Source', 'Mic/Aux', S.slLists?.sounds));
    if (kind === 'source') {
      const inside = v.scene ? scenes.filter((s) => s.name === v.scene) : scenes;
      kids.push(name('scene', 'Scene', 'The scene on air', scenes.map((s) => s.name), true),
        name('source', 'Source', 'Source name', [...new Set(inside.flatMap((s) => s.items))]),
        h('div', { class: 'field' }, seg([['flip', 'Switch'], ['yes', 'Show'], ['no', 'Hide']], v.show === undefined ? 'flip' : v.show ? 'yes' : 'no',
          (x) => store({ show: x === 'flip' ? undefined : x === 'yes' }, true))));
    }
    kids.push(needsOn('streamlabs') || hint('Sent to Streamlabs Desktop on this computer.'));
  } else if (t === 'twitch') {
    const v = a.twitch;
    const kind = twitchKind(v);
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'What to do on Twitch', onchange: (e) => set({ twitch: TWITCH_NEW[e.target.value] || e.target.value }, true),
    }, TWITCH_DO.map(([k, label]) => h('option', { value: k, selected: k === kind }, label)))));
    const words = (label, max, placeholder, value, store) => field(label, h('input', {
      type: 'text', value, maxlength: max, placeholder, 'aria-label': label, oninput: (e) => set({ twitch: store(e.target.value) }, false, tag),
    }));
    if (kind === 'say') kids.push(words('Message', 500, 'Back in five minutes', v.say, (say) => ({ say })));
    if (kind === 'title') kids.push(words('Title', 140, 'What’s on today', v.title, (title) => ({ title })));
    if (kind === 'marker') kids.push(words('Description', 140, 'Can be empty', v.marker || '', (marker) => (marker.trim() ? { marker } : 'marker')));
    if (kind === 'ad') {
      kids.push(field('Seconds', seg([30, 60, 90, 120, 150, 180].map((n) => [n, String(n)]), v.ad, (n) => set({ twitch: { ad: Number(n) } }, true))));
    }
    kids.push(needsOn('twitch') || hint({
      clip: 'Clips the last half minute. You find it among your clips on Twitch. Works only while you’re live.',
      marker: 'Marks this moment of the stream, to find it again in the recording. Works only while you’re live, with past broadcasts stored.',
      ad: 'For Twitch affiliates and partners, while live.',
      snooze_ad: 'Puts the next ad off by five minutes. For affiliates and partners who have ads scheduled.',
      shield: 'Shield mode is what you set it to do on Twitch, for when a chat is under attack.',
      clear_chat: 'Removes every message from the chat, for everyone.',
      say: 'Sent as you, in your own chat.',
    }[kind] || 'For the channel you’re signed in to.'));
  } else if (t === 'discord') {
    const v = a.discord;
    const kind = typeof v !== 'object' ? v : v.soundboard !== undefined ? 'soundboard' : 'join';
    loadDiscordSounds();
    const sounds = S.discordSounds || [];
    // Offered only once Discord has said which sounds there are: not every version of it does.
    const can = sounds.length || kind === 'soundboard' ? [...DISCORD_DO, ['soundboard', 'Play a sound from its soundboard']] : DISCORD_DO;
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'What Discord does', onchange: (e) => set({ discord: { join: { join: '' }, soundboard: { soundboard: '' } }[e.target.value] || e.target.value }, true),
    }, can.map(([k, label]) => h('option', { value: k, selected: k === kind }, label)))));
    if (kind === 'join') {
      loadDiscordChannels();
      const all = S.discordChannels || [];
      const known = all.some((c) => c.id === v.join);
      kids.push(field('Voice channel', h('select', {
        'aria-label': 'Voice channel', onchange: (e) => {
          const c = all.find((x) => x.id === e.target.value);
          if (c) set({ discord: { join: c.id, name: c.name } }, true);
        },
      }, v.join ? null : h('option', { value: '', selected: true }, all.length ? 'Choose a channel' : 'No channels yet'),
      v.join && !known ? h('option', { value: v.join, selected: true }, raw(v.name || v.join)) : null,
      all.map((c) => h('option', { value: c.id, selected: c.id === v.join }, raw(`${c.name} · ${c.server}`))))),
      h('div', { class: 'row' }, h('button', { class: 'btn small', onclick: () => loadDiscordChannels(true) }, 'Fetch channels')));
    }
    if (kind === 'soundboard') {
      const known = sounds.some((s) => s.id === v.soundboard);
      kids.push(field('Sound', h('select', {
        'aria-label': 'Sound', onchange: (e) => {
          const s = sounds.find((x) => x.id === e.target.value);
          if (s) set({ discord: { soundboard: s.id, ...(s.server ? { server: s.server } : {}), name: s.name } }, true);
        },
      }, v.soundboard ? null : h('option', { value: '', selected: true }, sounds.length ? 'Choose a sound' : 'No sounds yet'),
      v.soundboard && !known ? h('option', { value: v.soundboard, selected: true }, raw(v.name || v.soundboard)) : null,
      sounds.map((s) => h('option', { value: s.id, selected: s.id === v.soundboard }, raw(`${s.name} · ${s.server_name || 'Discord'}`))))),
      h('div', { class: 'row' }, h('button', { class: 'btn small', onclick: () => loadDiscordSounds(true) }, 'Fetch sounds')));
    }
    kids.push(needsOn('discord') || hint({
      soundboard: 'Plays to everyone in the voice channel you’re in, as Discord’s own soundboard does. Sounds of another server need Nitro.',
      join: 'Joins the channel, also from another one. Pressed again, it leaves.',
      mute: 'Also ends being deafened, as Discord’s own button does.',
      push_to_talk: 'Switches between push to talk and voice activity. The key to hold is the one set in Discord.',
    }[kind] || 'Works while Discord’s desktop app is open, whatever is in front.'));
  } else if (t === 'claude') {
    // Allowing is only for a key's own press: it shows what's asked first.
    const can = CLAUDE_DO.filter(([k]) => (k !== 'allow' || press || a.claude === 'allow') && !(k === 'deny' && itself && a.claude !== 'deny'));
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'What to do with a Claude Code session', onchange: (e) => set({ claude: e.target.value }, true),
    }, can.map(([k, label]) => h('option', { value: k, selected: k === a.claude }, label)))));
    kids.push(needsClaude(a.claude) || hint({
      open: S.os === 'windows' ? 'Brings the window the session is in to the front. When a terminal has several tabs, it can’t pick the tab.' : 'Bringing a session’s window to the front works only on Windows for now.',
      allow: 'The first press shows on the key exactly what Claude asks to do. Press again to allow it. What doesn’t fit on the key, or changes a file, has to be answered in Claude Code.',
      deny: 'One press tells Claude no.',
    }[a.claude]));
  } else if (t === 'home_assistant') {
    const v = a.home_assistant || {};
    const store = (patch, structural = false) => {
      const next = { ...now().home_assistant, ...patch };
      for (const k of Object.keys(next)) if (next[k] === undefined || next[k] === '') delete next[k];
      set({ home_assistant: next }, structural, tag);
    };
    const problem = h('div', { class: 'hint bad' });
    kids.push(field('Service', h('input', {
      type: 'text', class: 'mono', value: v.service || '', list: 'ha-services', placeholder: 'light.toggle', spellcheck: 'false', 'aria-label': 'Service',
      oninput: (e) => store({ service: e.target.value.trim() }),
    }), h('datalist', { id: 'ha-services' }, HA_SERVICES.map((s) => h('option', { value: s })))),
    field('Entity', h('input', {
      type: 'text', class: 'mono', value: v.entity || '', list: 'ha-entities', placeholder: 'light.desk', spellcheck: 'false', 'aria-label': 'Entity',
      oninput: (e) => store({ entity: e.target.value.trim() || undefined }),
    }), h('datalist', { id: 'ha-entities' }, (S.haEntities || []).map((x) => h('option', { value: x.id }, raw(x.name))))),
    field('Extra data', h('input', {
      type: 'text', class: 'mono', value: v.data ? JSON.stringify(v.data) : '', placeholder: '{"brightness_pct": 50}', spellcheck: 'false', 'aria-label': 'Extra data',
      oninput: (e) => {
        const raw = e.target.value.trim();
        if (!raw) { problem.textContent = ''; store({ data: undefined }); return; }
        try {
          const d = JSON.parse(raw);
          const ok = d && typeof d === 'object' && !Array.isArray(d) && Object.values(d).every((x) => typeof x === 'boolean' || typeof x === 'string'
            || Number.isInteger(x) || (Array.isArray(x) && x.every(Number.isInteger)));
          problem.textContent = ok ? '' : tr('Use whole numbers, text, true or false, or lists of whole numbers.');
          if (ok) store({ data: d });
        } catch { problem.textContent = tr('That isn’t JSON yet, e.g. {"brightness_pct": 50}.'); }
      },
    }), problem),
    hint(S.doc.home_assistant ? 'Called on your Home Assistant. Extra data is what the service takes besides the entity, e.g. {"brightness_step_pct": 10} for light.turn_on on a turn.' : 'Set up Home Assistant under Settings › Connections first.', !S.doc.home_assistant));
    loadHaEntities();
  } else if (t === 'midi') {
    const v = a.midi || {};
    const kind = v.cc !== undefined ? 'cc' : v.program !== undefined ? 'program' : 'note';
    const store = (patch, structural = false) => {
      const next = { ...now().midi, ...patch };
      for (const k of Object.keys(next)) if (next[k] === undefined || next[k] === '') delete next[k];
      set({ midi: next }, structural, tag);
    };
    const num = (label, key, min, max, placeholder) => field(label, h('input', {
      type: 'number', min, max, value: v[key] ?? '', placeholder, 'aria-label': label,
      onchange: (e) => {
        const raw = e.target.value.trim();
        const n = Math.round(Number(raw));
        if (raw && (Number.isNaN(n) || n < min || n > max)) { toast(`Use ${min} to ${max}.`); e.target.value = now().midi?.[key] ?? ''; return; }
        store({ [key]: raw ? n : undefined });
      },
    }));
    loadMidiOutputs();
    kids.push(field('Output', h('select', {
      'aria-label': 'MIDI output',
      onchange: (e) => store({ device: e.target.value || undefined }, true),
    }, [h('option', { value: '', selected: !v.device }, 'The first one'), ...(S.midiOutputs || [])
      .concat(v.device && !(S.midiOutputs || []).includes(v.device) ? [v.device] : [])
      .map((o) => h('option', { value: o, selected: o === v.device }, o))])),
    field('Send', seg([['note', 'Note'], ['cc', 'Control change'], ['program', 'Program']], kind, (k) => {
      const { device, channel } = now().midi || {};
      const keep = { device, channel };
      set({ midi: { ...Object.fromEntries(Object.entries(keep).filter(([, x]) => x !== undefined)), ...(k === 'note' ? { note: 60 } : k === 'cc' ? { cc: 1, value: 127 } : { program: 0 }) } }, true);
    })),
    kind === 'note' ? h('div', { class: 'row' }, h('div', { class: 'grow' }, num('Note', 'note', 0, 127, '60')), h('div', { class: 'grow' }, num('Velocity', 'velocity', 1, 127, '100')))
      : kind === 'cc' ? h('div', { class: 'row' }, h('div', { class: 'grow' }, num('Controller', 'cc', 0, 127, '1')), h('div', { class: 'grow' }, num('Value', 'value', 0, 127, '127')))
        : num('Program', 'program', 0, 127, '0'),
    num('Channel', 'channel', 1, 16, '1'),
    hint(kind === 'note' ? 'Plays the note for a moment. 60 is middle C.' : 'To reach a music app, send to a virtual port such as loopMIDI and pick that port in the app.'));
  } else if (t === 'seek') {
    kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
      h('div', { class: 'grow' }, h('input', {
        type: 'number', step: 1, value: a.seek, 'aria-label': 'Seconds to seek',
        oninput: (e) => { const n = Math.round(Number(e.target.value)); if (!Number.isNaN(n)) set({ seek: n }, false, tag); },
      })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, 'seconds'))),
    hint(`${turning ? 'Each notch jumps' : 'Jumps'} this far ahead in what’s playing (negative: back)${turning ? '; turning back jumps back' : ''}. Works with apps that show in Windows’ media controls and allow it.`));
  } else if (t === 'text') {
    kids.push(h('div', { class: 'field' }, h('textarea', {
      rows: 2, value: a.text, placeholder: 'Text to type', 'aria-label': 'Text',
      oninput: (e) => set({ text: e.target.value }, false, tag),
    })));
  } else if (t === 'media') {
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'Media key', onchange: (e) => set({ media: e.target.value }, true),
    }, MEDIA.map(([v, label]) => h('option', { value: v, selected: v === a.media }, label)))));
  } else if (t === 'volume' || t === 'scroll') {
    const unit = t === 'volume' ? '%' : (Math.abs(a[t]) === 1 ? 'notch' : 'notches');
    kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
      h('div', { class: 'grow' }, h('input', {
        type: 'number', step: 1, value: a[t], 'aria-label': t === 'volume' ? 'Volume change' : 'Scroll amount',
        oninput: (e) => { const n = Math.round(Number(e.target.value)); if (!Number.isNaN(n)) set({ [t]: n }, false, tag); },
      })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, unit)),
      hint(t === 'volume'
        ? (turning ? 'Each notch raises the volume this much; turning back lowers it.' : 'Raises the volume this much (negative lowers it).')
        : (turning ? 'Scrolls down per notch; turning back scrolls up.' : 'Positive scrolls down, negative scrolls up.'))));
  } else if (t === 'run') {
    const argv = Array.isArray(a.run) ? a.run : [a.run];
    const program = argv[0] || '';
    const args = joinArgs(argv.slice(1));
    const store = (prog, argText) => {
      const rest = splitArgs(argText);
      return { run: rest.length ? [prog, ...rest] : prog };
    };
    const progInput = h('input', {
      type: 'text', value: program, placeholder: 'notepad.exe', spellcheck: 'false', 'aria-label': 'Program',
      oninput: (e) => set(store(e.target.value.trim(), argInput.value), false, tag),
    });
    const argInput = h('input', {
      type: 'text', value: args, placeholder: 'Arguments (optional)', spellcheck: 'false', 'aria-label': 'Arguments',
      oninput: (e) => set(store(progInput.value.trim(), e.target.value), false, `${tag}:args`),
    });
    kids.push(h('div', { class: 'field' }, h('div', { class: 'row' }, h('div', { class: 'grow' }, progInput),
      h('button', {
        class: 'btn small', onclick: async () => {
          const picked = await MH.call('pickProgram');
          if (picked) set(store(picked, argInput.value), true);
        },
      }, 'Browse…'))),
    h('div', { class: 'field' }, argInput),
    program ? null : hint('A program name or the full path to one.'));
  } else if (t === 'profile') {
    const others = S.doc.profiles.map((p) => p.name);
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'Profile', onchange: (e) => set({ profile: e.target.value }, true),
    }, others.map((n) => h('option', { value: n, selected: n === a.profile }, raw(n))))),
    others.length < 2 ? hint('Add another profile to switch to.') : null);
  } else if (t === 'lights') {
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'Lights switch', onchange: (e) => set({ lights: e.target.value }, true),
    }, LIGHT_SWITCH_ACTIONS.map(([v, l]) => h('option', { value: v, selected: a.lights === v }, l)))),
    hint('The switch over every profile’s lighting: profiles keep their colors and effects.'));
  } else if (t === 'lighting') {
    const back = a.lighting === 'profile';
    const l = back ? {} : a.lighting;
    const store = (patch, structural, tg) => {
      const next = { ...(typeof now().lighting === 'object' ? now().lighting : {}), ...patch };
      for (const k of Object.keys(next)) if (next[k] === undefined) delete next[k];
      if (next.lights === 'all') delete next.lights;
      // Something has to be set: a steady light, when all of it was cleared.
      if (!next.effect && !next.color && next.brightness === undefined) next.effect = 'static';
      set({ lighting: next }, structural, tg);
    };
    kids.push(h('div', { class: 'field' }, seg([['set', 'Set it'], ['profile', 'Back to the profile’s']], back ? 'profile' : 'set',
      (v) => set(v === 'profile' ? { lighting: 'profile' } : defaultAction('lighting'), true))));
    if (back) {
      kids.push(hint('Takes off what other keys set, so the profile’s own lighting shows.'));
    } else {
      kids.push(field('Effect', h('select', {
        'aria-label': 'Effect', onchange: (e) => store({ effect: e.target.value || undefined }, true),
      }, [['', 'As it is'], ...EFFECTS].map(([v, label]) => h('option', { value: v, selected: v === (l.effect || '') }, label)))),
      !l.effect || COLOR_EFFECTS.includes(l.effect) ? colorField({ label: 'Color', value: l.color, tag, set: (v, s, tg) => store({ color: v }, s, tg) }) : null,
      levelField({ label: 'Brightness', value: l.brightness, def: 100, tag, set: (v, s, tg) => store({ brightness: v }, s, tg) }),
      field('Which LEDs', h('select', {
        'aria-label': 'Which LEDs', onchange: (e) => store({ lights: e.target.value }, true),
      }, LIGHTS.map(([v, label]) => h('option', { value: v, selected: v === (l.lights || 'all') }, label)))),
      hint(itself ? 'Goes over the profile’s lighting, until the profile changes or it goes back to the profile’s.' : 'Goes over the profile’s lighting. The same key again takes it off, and so does switching profiles.'));
    }
  } else if (t === 'sound') {
    const stop = a.sound === 'stop';
    const s = soundOf(a);
    const random = s.folder !== undefined;
    const what = random ? 'folder' : 'file';
    const store = (patch, structural = true, tg = null) => {
      const next = { ...soundOf(now()), ...patch };
      if (next.volume === undefined || next.volume === 100) delete next.volume;
      if (next.again === 'stop') delete next.again;
      for (const k of ['loop', 'fade_in', 'fade_out', 'output']) if (!next[k]) delete next[k];
      set({ sound: Object.keys(next).length === 1 && next.file !== undefined ? next.file : next }, structural, tg);
    };
    kids.push(h('div', { class: 'field' }, seg([['file', 'A sound'], ['folder', 'Random'], ['stop', 'Stop sounds']], stop ? 'stop' : what,
      (v) => set({ sound: v === 'stop' ? 'stop' : v === 'folder' ? { folder: '' } : '' }, true))));
    if (stop) {
      kids.push(hint('Stops every sound MisterHUB is playing.'));
    } else {
      kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
        h('div', { class: 'grow' }, h('input', {
          type: 'text', value: s[what] || '', placeholder: random ? 'A folder of sounds' : 'A sound file', spellcheck: 'false',
          'aria-label': random ? 'Folder' : 'Sound file',
          oninput: (e) => store({ [what]: e.target.value.trim() }, false, tag),
        })),
        h('button', {
          class: 'btn small', onclick: async () => {
            const picked = await MH.call(random ? 'pickSoundFolder' : 'pickSound');
            if (picked) store({ [what]: picked });
          },
        }, 'Browse…'))),
      levelField({ label: 'Volume', value: s.volume, def: 100, tag: `${tag}:volume`, set: (v, st, tg) => store({ volume: v }, st, tg) }),
      field('Pressed again while it plays', h('select', {
        'aria-label': 'Pressed again while it plays', onchange: (e) => store({ again: e.target.value }),
      }, SOUND_AGAIN.map(([v, label]) => h('option', { value: v, selected: v === (s.again || 'stop') }, label)))),
      toggle('Loop until stopped', s.loop, (on) => store({ loop: on })),
      // Only Windows' player can be turned up and down as it plays, or play somewhere else.
      S.os !== 'windows' ? null : h('div', { class: 'two' }, [['fade_in', 'Fade in'], ['fade_out', 'Fade out']].map(([k, label]) => field(label, h('select', {
        'aria-label': label, onchange: (e) => store({ [k]: Number(e.target.value) }),
      }, [...new Set([...FADES, s[k] || 0])].sort((x, y) => x - y).map((n) => h('option', { value: n, selected: n === (s[k] || 0) }, n ? `${n} s` : 'Off')))))),
      S.os !== 'windows' ? null : soundOutput(s.output, (v) => store({ output: v }), true),
      hint(random ? 'Plays one of the folder’s sounds, another one each time.' : 'MP3, WAV, M4A, AAC, WMA, FLAC, OGG or Opus.'));
    }
  } else if (t === 'close') {
    const c = closeOf(a);
    const store = (app, force, structural) => set({ close: force ? { app: app || IN_FRONT, force: true } : app || IN_FRONT }, structural, structural ? null : tag);
    loadOpenApps();
    kids.push(h('div', { class: 'field' }, h('input', {
      type: 'text', value: c.app || '', placeholder: 'The app in front', spellcheck: 'false', 'aria-label': 'App', list: 'open-apps-close',
      oninput: (e) => store(e.target.value.trim(), closeOf(now()).force, false),
    }), h('datalist', { id: 'open-apps-close' }, (S.openApps || []).map((w) => h('option', { value: w.exe }, w.title)))),
    h('div', { class: 'field' }, seg([['ask', 'Close'], ['force', 'Force quit']], c.force ? 'force' : 'ask', (v) => store(closeOf(now()).app, v === 'force', true))),
    c.force ? hint('Ends the app at once. Anything unsaved in it is lost.', true)
      : hint('Closes its windows as their close button does, so it can ask about unsaved work. Name a program (spotify) or leave it empty for the app in front.'));
  } else if (t === 'page') {
    const n = Math.max(pageCount(P()), typeof a.page === 'number' ? a.page : 0);
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'Page', onchange: (e) => set({ page: /^\d+$/.test(e.target.value) ? Number(e.target.value) : e.target.value }, true),
    }, [['next', 'Next page'], ['previous', 'Previous page'], ...Array.from({ length: n }, (_, i) => [String(i + 1), `Page ${i + 1}`])]
      .map(([v, l]) => h('option', { value: v, selected: String(a.page) === v }, l)))),
    hint(pageCount(P()) > 1 ? 'Next and previous go round from the last page to the first.' : 'This profile has one page: add one with + above the hub.'));
  } else if (t === 'last_profile') {
    kids.push(hint('To the profile that was on the hub before this one. Pressed there, a key like this comes back here.'));
  } else if (t === 'pin') {
    kids.push(h('div', { class: 'field' }, seg(PIN_TO, a.pin, (v) => set({ pin: v }, true))),
      hint('While it stays, the hub doesn’t change profile by itself, whatever app is in front. The key has a green dot then. It’s over when MisterHUB restarts.'));
  } else if (t === 'stopwatch') {
    kids.push(h('div', { class: 'field' }, seg([['start', 'Start / pause'], ['reset', 'Reset']], a.stopwatch, (v) => set({ stopwatch: v }, true))),
      hint('Show it with the Stopwatch reading, on another key or on this one.'));
  } else if (t === 'monitor_input') {
    const store = (patch) => set({ monitor_input: { ...now().monitor_input, ...patch } }, true);
    const m = a.monitor_input;
    const picked = listOf(m.input).map((x) => (typeof x === 'string' ? x.toLowerCase() : x));
    const others = picked.filter((x) => !MONITOR_INPUTS.some(([v]) => v === x));
    kids.push(h('div', { class: 'field' }, h('select', {
      'aria-label': 'Which monitor', onchange: (e) => store({ monitor: Number(e.target.value) === 1 ? undefined : Number(e.target.value) }),
    }, [1, 2, 3, 4].concat(m.monitor > 4 ? [m.monitor] : []).map((n) => h('option', { value: n, selected: n === (m.monitor || 1) }, `Monitor ${n}`)))),
    field('Inputs', h('div', { class: 'chips inputs' }, [...MONITOR_INPUTS, ...others.map((x) => [x, inputName(x)])].map(([v, label]) => h('button', {
      class: `chip${picked.includes(v) ? ' on' : ''}`, 'aria-pressed': String(picked.includes(v)),
      onclick: () => {
        const next = picked.includes(v) ? picked.filter((x) => x !== v) : [...picked, v];
        if (!next.length) { toast('Pick at least one input.'); return; }
        store({ input: next.length === 1 ? next[0] : next });
      },
    }, label)))),
    hint(picked.length > 1 ? 'Each press goes to the next of these inputs.' : 'Goes to this input. Pick another too, and the key goes back and forth.'),
    hint('Works on monitors that allow it (DDC/CI), as most desktop ones do. Some makers number their inputs differently: try another if the wrong one shows. Monitors are counted in the order Windows lists them.'));
  } else if (t === 'app_volume') {
    const v = typeof a.app_volume === 'object' ? a.app_volume : { step: a.app_volume };
    const muting = v.step === 'mute';
    const store = (step, app) => set({ app_volume: app ? { app, step } : step }, false, tag);
    const appInput = h('input', {
      type: 'text', value: appsText(v.app), placeholder: 'The app in front', spellcheck: 'false', 'aria-label': 'App',
      oninput: (e) => store(muting ? 'mute' : Number(stepInput.value) || 0, appsOf(e.target.value)),
    });
    if (!turning) {
      kids.push(h('div', { class: 'field' }, seg([['level', 'Change volume'], ['mute', 'Mute / unmute']], muting ? 'mute' : 'level',
        (m) => { const { app } = Object(now().app_volume); const by = m === 'mute' ? 'mute' : 5; set({ app_volume: app ? { app, step: by } : by }, true); })));
    }
    if (muting) {
      kids.push(h('div', { class: 'field' }, appInput),
        hint('Mutes one app, as in Windows’ volume mixer, or unmutes it. Name a program (spotify), several with commas between (spotify, vlc), or leave it empty for the app in front.'));
    }
    const stepInput = h('input', {
      type: 'number', step: 1, value: v.step, 'aria-label': 'Volume change',
      oninput: (e) => { const n = Math.round(Number(e.target.value)); if (!Number.isNaN(n)) store(n, appsOf(appInput.value)); },
    });
    if (!muting) kids.push(h('div', { class: 'field' }, h('div', { class: 'row' }, h('div', { class: 'grow' }, stepInput),
      h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, '%'))),
    h('div', { class: 'field' }, appInput),
    hint(`${turning ? 'Each notch changes' : 'Changes'} one app’s volume, as in Windows’ volume mixer. Name a program (spotify), several with commas between (spotify, vlc), or leave it empty for the app in front.`));
  } else if (t === 'mic') {
    const toggle = a.mic === 'mute';
    kids.push(h('div', { class: 'field' }, seg([['mute', 'Turn on / off'], ['level', 'Change level']], toggle ? 'mute' : 'level',
      (v) => set({ mic: v === 'mute' ? 'mute' : (turning ? 2 : 5) }, true))));
    if (toggle) {
      kids.push(hint('Mutes the default microphone, or unmutes it. A key showing the Microphone reading says which.'));
    } else {
      kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
        h('div', { class: 'grow' }, h('input', {
          type: 'number', step: 1, value: a.mic, 'aria-label': 'Microphone level change',
          oninput: (e) => { const n = Math.round(Number(e.target.value)); if (!Number.isNaN(n)) set({ mic: n }, false, tag); },
        })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, '%'))),
      hint(turning ? 'Each notch raises the microphone’s level this much; turning back lowers it.' : 'Raises the microphone’s level this much (negative lowers it).'));
    }
  } else if (t === 'brightness') {
    const brightnessOf = (x) => (typeof x.brightness === 'object' ? x.brightness : { step: x.brightness });
    const b = brightnessOf(a);
    const store = (step, monitor, structural) => set({ brightness: monitor ? { monitor, step } : step }, structural, structural ? null : tag);
    kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
      h('div', { class: 'grow' }, h('input', {
        type: 'number', step: 1, value: b.step, 'aria-label': 'Brightness change',
        oninput: (e) => { const n = Math.round(Number(e.target.value)); if (!Number.isNaN(n)) store(n, brightnessOf(now()).monitor, false); },
      })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, '%'))),
    h('div', { class: 'field' }, h('select', {
      'aria-label': 'Which monitor', onchange: (e) => store(brightnessOf(now()).step, Number(e.target.value) || undefined, true),
    }, [[0, 'Every monitor'], [1, 'Monitor 1'], [2, 'Monitor 2'], [3, 'Monitor 3'], [4, 'Monitor 4']]
      .concat(b.monitor > 4 ? [[b.monitor, `Monitor ${b.monitor}`]] : [])
      .map(([v, label]) => h('option', { value: v, selected: v === (b.monitor || 0) }, label)))),
    hint(`${turning ? 'Each notch changes' : 'Changes'} the monitor’s own brightness, the one its buttons set. Most desktop monitors allow it (DDC/CI); laptop screens usually don’t. Monitors are counted in the order Windows lists them.`));
  } else if (t === 'hub_brightness') {
    kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
      h('div', { class: 'grow' }, h('input', {
        type: 'number', step: 1, value: a.hub_brightness, 'aria-label': 'Hub brightness change',
        oninput: (e) => { const n = Math.round(Number(e.target.value)); if (!Number.isNaN(n)) set({ hub_brightness: n }, false, tag); },
      })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, '%'))),
    hint(`${turning ? 'Each notch makes' : 'Makes'} the keypad and dial screens brighter (negative: darker), over what the profile sets, until MisterHUB stops.`));
  } else if (t === 'timer') {
    const stop = a.timer === 'stop';
    kids.push(h('div', { class: 'field' }, seg([['start', 'Start / pause'], ['stop', 'Stop']], stop ? 'stop' : 'start',
      (v) => set({ timer: v === 'stop' ? 'stop' : 25 }, true))));
    if (!stop) {
      kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
        h('div', { class: 'grow' }, h('input', {
          type: 'number', min: 1, max: 1440, step: 1, value: a.timer, 'aria-label': 'Timer minutes',
          oninput: (e) => { const n = Math.round(Number(e.target.value)); if (n >= 1 && n <= 1440) set({ timer: n }, false, tag); },
        })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, 'minutes'))),
      hint('Starts a countdown, or pauses and resumes the one going. Show it with the Timer reading.'));
    } else kids.push(hint('Clears the countdown.'));
  } else if (t === 'output' || t === 'input') {
    kids.push(deviceField(t, a[t], (v) => set({ [t]: v }, true)));
  } else if (t === 'wait') {
    kids.push(h('div', { class: 'field' }, h('div', { class: 'row' },
      h('div', { class: 'grow' }, h('input', {
        type: 'number', min: 0, max: WAIT_MAX_MS, step: 50, value: a.wait, 'aria-label': 'Wait',
        oninput: (e) => { const n = Math.round(Number(e.target.value)); if (!Number.isNaN(n)) set({ wait: Math.max(0, Math.min(WAIT_MAX_MS, n)) }, false, tag); },
      })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, 'ms'))));
  } else if (t === 'let_go') {
    kids.push(hint('Lets go of every key the steps before hold down.'));
  } else if (t === 'plugin') {
    kids.push(pluginStepEditor(a.plugin, set));
  } else if (t === 'macro') {
    kids.push(macroEditor({ get, set, tag, itself }));
  } else if (t === 'by_app') {
    kids.push(byAppEditor({ get, set, tag, turning, itself }));
  }
  return h('div', { class: step ? 'action step' : 'action' },
    caption ? h('div', { class: 'cap' }, captionIcon ? icon(captionIcon) : null, caption) : null, kids);
}

/**
 * Picks a playback (`output`) or recording (`input`) device by name, or "next" to go round
 * them. The names come from Windows when the window first needs them.
 */
function deviceField(kind, value, set) {
  S.audio ||= {};
  if (!S.audio[kind]) {
    S.audio[kind] = [];
    MH.call('audioDevices', { input: kind === 'input' })
      .then((list) => { S.audio[kind] = list || []; if (!busy()) renderPanel(); })
      .catch(() => {});
  }
  const names = S.audio[kind].map((d) => d.name);
  const options = [['next', kind === 'input' ? 'Next microphone' : 'Next speakers or headphones'],
    ...names.map((n) => [n, n])];
  if (value !== 'next' && !names.includes(value)) options.push([value, `${value} (not plugged in now)`]);
  return [h('div', { class: 'field' }, h('select', {
    'aria-label': kind === 'input' ? 'Recording device' : 'Playback device',
    onchange: (e) => set(e.target.value),
  }, options.map(([v, label]) => h('option', { value: v, selected: v === value }, v === label ? raw(label) : label)))),
  hint(kind === 'input'
    ? 'Makes it the microphone every app records from, calls included, as Windows’ Sound settings do.'
    : 'Makes it where every app plays, calls included, as Windows’ Sound settings do.')];
}

/** Set what goes for every sound, or clear it. */
const soundSetting = (k, v, panel, tag = null) => commit((d) => {
  d.sounds ||= {};
  setOrDel(d.sounds, k, v || undefined);
  if (!Object.keys(d.sounds).length) delete d.sounds;
}, { panel, tag });

/**
 * Where sounds play: Windows' own device, another one, or both. `own` is for one sound, which
 * otherwise goes by what Settings says for all of them.
 */
function soundOutput(value, set, own = false) {
  S.audio ||= {};
  if (!S.audio.output) {
    S.audio.output = [];
    MH.call('audioDevices', { input: false })
      .then((list) => { S.audio.output = list || []; if (!busy()) renderPanel(); })
      .catch(() => {});
  }
  const usual = (n) => !n.trim() || n.trim().toLowerCase() === 'default';
  const list = value === undefined ? [] : listOf(value);
  const other = list.find((n) => !usual(n));
  const both = !!other && list.some(usual);
  const names = S.audio.output.map((d) => d.name);
  const options = [...(own ? [['', 'As set under Settings › General']] : []), ['default', 'Windows’ own playback device'], ...names.map((n) => [n, n])];
  if (other && !names.includes(other)) options.push([other, `${other} (not plugged in now)`]);
  const at = other || (value === undefined && own ? '' : 'default');
  return [field(own ? 'Plays on' : 'Sounds play on', h('select', {
    'aria-label': own ? 'Plays on' : 'Sounds play on',
    onchange: (e) => {
      const v = e.target.value;
      set(!v || (v === 'default' && !own) ? undefined : both && v !== 'default' ? ['default', v] : v);
    },
  }, options.map(([v, label]) => h('option', { value: v, selected: v === at }, v === label ? raw(label) : label)))),
  other ? toggle('On Windows’ own device too, so you hear it', both, (on) => set(on ? ['default', other] : other)) : null];
}

/** The steps of a macro, each with its own editor, in order. */
function macroEditor({ get, set, tag, itself }) {
  const steps = () => [...(get()?.macro || [])];
  const store = (list, structural, t) => set(list.length ? { macro: list } : undefined, structural, t);
  const move = (j, by) => { const l = steps(); const [s] = l.splice(j, 1); l.splice(j + by, 0, s); store(l, true); };
  const list = steps();
  /** Add the steps `make` gives after those there are, but for ones not filled in yet. */
  const add = async (make) => {
    const made = await make(steps().some((s) => s.game_keys !== undefined));
    if (!made) return;
    const all = [...steps().filter((s) => s.keys !== ''), ...made];
    store(all.slice(0, MACRO_STEPS), true);
    if (all.length > MACRO_STEPS) toast(`A macro has up to ${MACRO_STEPS} steps, so the last ones were left out.`);
  };
  return h('div', { class: 'steps' },
    list.map((s, j) => h('div', { class: 'step-row', ...dropRow(j, move) },
      stepGrip(j, list.length),
      h('div', { class: 'grow' }, actionEditor({
        caption: null, step: true, itself, tag: `${tag}:${j}`,
        get: () => steps()[j],
        set: (a, structural, t) => {
          const l = steps();
          if (a === undefined) l.splice(j, 1); else l[j] = a;
          store(l, structural || a === undefined, t);
        },
      })),
      h('div', { class: 'step-tools' },
        h('button', { class: 'icon-btn', title: 'Move up', 'aria-label': `Move step ${j + 1} up`, disabled: j === 0, onclick: () => move(j, -1) }, icon('up')),
        h('button', { class: 'icon-btn', title: 'Move down', 'aria-label': `Move step ${j + 1} down`, disabled: j === list.length - 1, onclick: () => move(j, 1) }, icon('chevron')),
        h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': `Remove step ${j + 1}`, onclick: () => { const l = steps(); l.splice(j, 1); store(l, true); } }, icon('x'))))),
    h('div', { class: 'row wrap' },
      h('button', { class: 'btn small', disabled: list.length >= MACRO_STEPS, onclick: () => store([...steps(), { keys: '' }], true) }, 'Add step'),
      h('button', { class: 'btn small', disabled: list.length >= MACRO_STEPS, onclick: () => store([...steps(), { wait: 200 }], true) }, 'Add a wait'),
      h('button', { class: 'btn small', disabled: list.length >= MACRO_STEPS, onclick: () => add(recordSteps) }, 'Record…'),
      h('button', { class: 'btn small', disabled: list.length >= MACRO_STEPS, onclick: () => add(keysInARow) }, 'Keys in a row…')),
    hint('The steps run one after another. A wait pauses before the next step. Press the key again while they run to stop them.'));
}

/* ------------------------------------------------------------------ recording a macro */

const MODIFIERS = ['ctrl', 'shift', 'alt', 'win'];
/** A key held this long is held on purpose, not just pressed. */
const HELD_MS = 500;
/** Ctrl and the like, held for another key, are held a while by anyone who takes their time. */
const HELD_FOR_ANOTHER_MS = 1500;
/** The keys, each once, with Ctrl, Shift, Alt and Windows first, as people write them. */
function inOrder(keys) {
  const all = [...new Set(keys)];
  return [...MODIFIERS.filter((m) => all.includes(m)), ...all.filter((k) => !MODIFIERS.includes(k))].join('+');
}

/** Keys going down and up (`[key, down, at]`, in milliseconds) as the steps of a macro. Keys held
 * for one other make a shortcut; one held for several, or for long, is held by a step of its own.
 * `game` presses them as game hotkeys; without `pauses`, only how long a key was held counts.
 * MisterHUB's import from MasterHUB does the same (`as_steps` in mhz.rs), and
 * tests/settings/recorded.json checks both. */
function stepsFrom(events, { game = false, pauses = true } = {}) {
  const end = events.at(-1)?.[2] ?? 0;
  const pressed = [];
  events.forEach(([key, down, at], n) => {
    const open = pressed.find((p) => p.key === key && p.up === Infinity);
    if (open && !down) { open.up = n; open.until = at; }
    else if (!open && down) pressed.push({ key, down: n, at, up: Infinity, until: end });
  });
  // Letters overlap when they're typed fast, so with them only what's let go before they are
  // counts as pressed while they're held.
  const covers = (p, q) => p.down < q.down && q.down < p.up && (MODIFIERS.includes(p.key) || q.up < p.up);
  for (const p of pressed) p.own = !pressed.some((q) => covers(p, q));
  // Held for long, which is then part of what it does.
  for (const p of pressed) p.long = p.until - p.at >= (MODIFIERS.includes(p.key) && !p.own ? HELD_FOR_ANOTHER_MS : HELD_MS);
  for (const p of pressed) {
    // Let go long before the key it was held for is, so that's only held with it until then.
    const before = pressed.some((q) => covers(p, q) && q.long && p.until + HELD_MS <= q.until);
    p.held = p.long || before || pressed.filter((q) => q.own && covers(p, q)).length > 1;
  }
  /** Whether how long things take counts at event `n`. */
  const timed = (n) => pauses || pressed.some((p) => p.long && p.down < n && n <= p.up);

  const out = [];
  let holding = [];
  /** When the last step was over. */
  let since = null;
  /** How much of `out` is worth keeping: not what only lets go or waits at the end. */
  let kept = 0;
  const wait = (at) => {
    const ms = Math.floor((Math.max(0, at - (since ?? at)) + 5) / 10) * 10;
    if (ms >= 20) out.push({ wait: Math.min(ms, WAIT_MAX_MS) });
  };
  const hold = (keys) => {
    const last = out.at(-1);
    if (last?.hold_keys) out[out.length - 1] = { hold_keys: inOrder([...last.hold_keys.split('+'), ...keys]) };
    else out.push({ hold_keys: inOrder(keys) });
  };
  events.forEach((_, n) => {
    const p = pressed.find((q) => q.down === n);
    if (p) {
      if (!p.own && !p.held) return;
      if (timed(n)) wait(p.at);
      const keys = [...(p.own || p.long ? pressed.filter((q) => covers(q, p) && !holding.includes(q.key)).map((q) => q.key) : []), p.key];
      if (p.held) {
        hold(keys);
        holding.push(...keys);
        since = p.at + 50;
      } else {
        out.push({ [game ? 'game_keys' : 'keys']: inOrder(keys) });
        since = p.at + (game ? 70 : 0);
        kept = out.length;
      }
      return;
    }
    const gone = pressed.find((q) => q.up === n && q.held);
    if (!gone) return;
    if (timed(n)) wait(gone.until);
    if (gone.long) kept = out.length;
    // All of them go up, so those still down are held again.
    while (out.length > kept && out.at(-1).hold_keys) out.pop();
    if (out.length && !out.at(-1).let_go) out.push({ let_go: 'all' });
    holding = holding.filter((k) => pressed.some((q) => q.key === k && q.down < n && q.up > n && q.held));
    if (holding.length) hold(holding);
    since = gone.until;
  });
  // Held to the very end.
  const last = pressed.findLast((q) => q.up === Infinity && q.long);
  if (last) { wait(last.until); kept = out.length; }
  return out.slice(0, kept);
}

/** The key of `e` in a recording: a number on the number pad is a key of its own there. */
function recordedKey(e) {
  const mod = { Control: 'ctrl', Shift: 'shift', Alt: 'alt', AltGraph: 'alt', Meta: 'win', OS: 'win' }[e.key];
  return mod || (/^Numpad\d$/.test(e.code) && /^\d$/.test(e.key) ? `num${e.key}` : keyName(e));
}

/** `list` in words, as a dialog shows it before it's added. */
function stepsShown(list) {
  return h('ol', { class: 'steps-shown' }, list.map((s) => h('li', { class: s.wait === undefined ? '' : 'wait' }, describeAction(s))));
}

/** A dialog that makes steps: `body(show)` is what it's made of, and `show(steps, why)` says what
 * there is by now, or what's wrong. Gives the steps, or null. */
async function makeSteps(title, body) {
  let made = [];
  const shown = h('div', { class: 'steps-made' });
  const show = (list, why = null) => {
    made = why ? [] : list;
    shown.replaceChildren(why ? hint(why, true) : list.length ? stepsShown(list) : hint('The steps show here.'));
    const add = $('#modal .btn.primary');
    if (add) add.disabled = !made.length;
  };
  const asked = modal({
    title, wide: true,
    body: () => h('div', { class: 'steps-maker' }, body(show), shown),
    buttons: [{ label: 'Cancel', value: false }, { label: 'Add the steps', value: true, kind: 'primary' }],
  });
  show(made);
  $('#modal input')?.focus();
  return (await asked) ? made : null;
}

const FOR_A_GAME = 'For a game, keys are pressed by their place on the keyboard, as game hotkeys are. Many online games don’t allow macros: check the rules first.';

/** Record keys as they're pressed. It hears them in this window only, while the dialog says so. */
async function recordSteps(game) {
  const how = { game, pauses: true };
  let events = [];
  let from = 0;
  let show;
  /** What a key was called as it went down, by its code: with Shift it can go by another name. */
  let called = {};
  const box = h('div', { class: 'rec-box', role: 'status' });
  const go = h('button', { class: 'btn' });
  const goSays = (text) => go.replaceChildren(...h('button', null, text).childNodes);
  const options = h('div');
  const redraw = () => show(stepsFrom(events, how));
  const drawOptions = () => keepFocus(options, () => options.replaceChildren(
    toggle('Keep my pauses', how.pauses, (on) => { how.pauses = on; drawOptions(); redraw(); }),
    toggle('For a game', how.game, (on) => { how.game = on; drawOptions(); redraw(); }),
    hint(FOR_A_GAME)));
  const stop = () => {
    if (S.macroRec !== rec) return;
    S.macroRec = null;
    window.removeEventListener('blur', stop);
    box.classList.remove('on');
    const any = stepsFrom(events, how).length > 0;
    box.replaceChildren(h('strong', null, any ? 'Recorded' : 'Nothing recorded'),
      h('span', null, any ? 'You can change each step once it’s added.' : 'Press Record, then the keys.'));
    goSays(any ? 'Record again' : 'Record');
    redraw();
    // Not a button Space or Enter would press by mistake if it was still being typed.
    if (dialog) go.focus();
  };
  const rec = {
    stop,
    key(e) {
      const down = e.type === 'keydown';
      if (down && e.key === 'Escape' && !e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey) { leaveEscape(); stop(); return; }
      const key = (!down && called[e.code]) || recordedKey(e);
      if (!key || e.repeat) return;
      if (down) called[e.code] = key; else delete called[e.code];
      const now = Math.round(e.timeStamp);
      if (!events.length) from = now;
      const add = (k, isDown) => events.push([k, isDown, now - from]);
      // One held since before it began, or let go where it wasn't heard.
      for (const [m, on] of Object.entries(modsOf(e))) {
        const had = events.findLast(([k]) => k === m)?.[1] ?? false;
        if (m !== key && on !== had) add(m, on);
      }
      add(key, down);
      redraw();
    },
  };
  const start = () => {
    events = [];
    called = {};
    readKeyboard();
    S.macroRec = rec;
    window.addEventListener('blur', stop);
    box.classList.add('on');
    box.replaceChildren(h('strong', null, 'Recording'), h('span', null, 'Press the keys as you would for real. Esc stops.'));
    goSays('Stop');
    redraw();
  };
  go.onclick = () => (S.macroRec === rec ? stop() : start());
  const made = makeSteps('Record steps', (tell) => {
    show = tell;
    return [h('div', { class: 'rec-row' }, box, go), options];
  });
  drawOptions();
  start();
  const list = await made;
  S.macroRec = null;
  window.removeEventListener('blur', stop);
  return list;
}

/** Steps for keys typed as a list, as a code or a combination is written down. */
function keysInARow(game) {
  const how = { keys: '', hold: '', pause: 0, game };
  return makeSteps('Keys in a row', (show) => {
    const redraw = () => {
      const keys = how.keys.split(/[\s,]+/).filter(Boolean);
      const hold = how.hold.trim();
      const wrong = [...keys, ...(hold ? [hold] : [])].map(comboProblem).find(Boolean);
      const wait = how.pause ? [{ wait: how.pause }] : [];
      const list = keys.flatMap((k, i) => [...(i || hold ? wait : []), { [how.game ? 'game_keys' : 'keys']: k }]);
      show(!keys.length ? [] : hold ? [{ hold_keys: hold }, ...list, { let_go: 'all' }] : list, wrong || null);
    };
    const options = h('div');
    const drawOptions = () => keepFocus(options, () => options.replaceChildren(
      toggle('For a game', how.game, (on) => { how.game = on; drawOptions(); redraw(); }),
      hint(FOR_A_GAME)));
    const field = (label, attrs, set) => h('div', { class: 'field' }, h('label', null, label),
      h('input', { 'aria-label': label, spellcheck: 'false', ...attrs, oninput: (e) => { set(e.target.value); redraw(); } }));
    drawOptions();
    return [
      field('Keys, with spaces between them', { type: 'text', class: 'mono', placeholder: 'w s d a w' }, (v) => { how.keys = v; }),
      h('div', { class: 'row' },
        h('div', { class: 'grow' }, field('Hold down meanwhile (optional)', { type: 'text', class: 'mono', placeholder: 'ctrl' }, (v) => { how.hold = v; })),
        h('div', { class: 'grow' }, field('Pause between them, in milliseconds', { type: 'number', min: 0, max: WAIT_MAX_MS, step: 10, value: 0 }, (v) => { how.pause = Math.max(0, Math.min(WAIT_MAX_MS, Math.round(Number(v)) || 0)); }))),
      options,
    ];
  });
}

function isSplit(turn) { return !!turn && (turn.clockwise !== undefined || turn.anticlockwise !== undefined); }

function flip(a) {
  if (!a) return a;
  if (a.volume !== undefined) return { volume: -a.volume };
  if (a.scroll !== undefined) return { scroll: -a.scroll };
  if (typeof a.mic === 'number') return { mic: -a.mic };
  if (a.seek !== undefined) return { seek: -a.seek };
  if (a.hub_brightness !== undefined) return { hub_brightness: -a.hub_brightness };
  if (a.brightness !== undefined) {
    return typeof a.brightness === 'object' ? { brightness: { ...a.brightness, step: -a.brightness.step } } : { brightness: -a.brightness };
  }
  if (a.app_volume !== undefined && a.app_volume !== 'mute' && a.app_volume.step !== 'mute') {
    return typeof a.app_volume === 'object' ? { app_volume: { ...a.app_volume, step: -a.app_volume.step } } : { app_volume: -a.app_volume };
  }
  if (a.by_app) return { by_app: Object.fromEntries(Object.entries(a.by_app).map(([app, x]) => [app, flip(x)])) };
  return clone(a);
}

const OTHER_APP = '*';
/** A different action for each app in front: a row per app, and one for any other app. */
function byAppEditor({ get, set, tag, turning, itself }) {
  const map = () => ({ ...(get()?.by_app || {}) });
  const store = (m, structural, t) => set(Object.keys(m).length ? { by_app: m } : undefined, structural, t);
  const rows = Object.entries(map()).sort(([x], [y]) => (x === OTHER_APP) - (y === OTHER_APP));
  const rename = (from, text) => {
    const to = normalApp(text);
    if (!to) { toast('Give a program’s name, such as spotify, not its path.'); return false; }
    if (to === from) return to;
    const m = map();
    if (to in m) { toast(`“${to}” already has a row.`); return false; }
    store(Object.fromEntries(Object.entries(m).map(([k, v]) => [k === from ? to : k, v])), true);
    return to;
  };
  const nextApp = (m) => {
    const free = (P().apps || []).map(normalApp).find((a) => a && !(a in m));
    if (free) return free;
    let n = 'app';
    for (let i = 2; n in m; i++) n = `app${i}`;
    return n;
  };
  return h('div', { class: 'steps by-app' },
    rows.map(([app]) => h('div', { class: 'step-row' },
      h('div', { class: 'grow' },
        app === OTHER_APP
          ? h('div', { class: 'cap' }, 'Any other app')
          : h('input', {
            type: 'text', class: 'mono', value: app, placeholder: 'spotify', spellcheck: 'false', 'aria-label': 'App',
            onchange: (e) => { e.target.value = rename(app, e.target.value.trim()) || app; },
          }),
        actionEditor({
          caption: null, inner: true, turning, itself, tag: `${tag}:${app}`,
          get: () => map()[app],
          set: (x, s, t) => { const m = map(); if (x === undefined) delete m[app]; else m[app] = x; store(m, s || x === undefined, t); },
        })),
      h('div', { class: 'step-tools' },
        h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': `Remove ${app === OTHER_APP ? 'any other app' : app}`, onclick: () => { const m = map(); delete m[app]; store(m, true); } }, icon('x'))))),
    h('div', { class: 'row' },
      h('button', { class: 'btn small', onclick: () => { const m = map(); m[nextApp(m)] = { keys: '' }; store(m, true); } }, 'Add an app'),
      OTHER_APP in map() ? null : h('button', { class: 'btn small', onclick: () => { const m = map(); m[OTHER_APP] = { media: 'play_pause' }; store(m, true); } }, 'Add “any other app”')),
    hint('Runs the action for the app in front. Name a program (spotify, ms-teams), or a program and words in its window title (chrome: YouTube Music).'));
}

/** Edits `obj().turn` (the object is looked up fresh on every change). */
function turnEditor({ id, obj, ensure, labels, pressMute = false, brief = false }) {
  const turn = obj()?.turn;
  // A turn that is set decides the mode; the remembered choice only covers an empty one.
  const modeKey = `${S.p}:${id}`;
  const mode = turn ? (isSplit(turn) ? 'split' : 'same') : (S.turnMode[modeKey] || 'same');
  const store = (fn, structural, tag) => commit(() => {
    const o = ensure();
    fn(o);
    if (o.turn && typeof o.turn === 'object' && !Object.keys(o.turn).length) delete o.turn;
  }, { panel: structural, tag });
  const out = [seg([['same', 'Same both ways'], ['split', 'One for each way']], mode, (m) => {
    S.turnMode[modeKey] = m;
    const shown = obj()?.turn;
    store((o) => {
      if (m === 'split') {
        const a = shown && !isSplit(shown) ? shown : undefined;
        o.turn = a ? { clockwise: clone(a), anticlockwise: flip(a) } : {};
      } else {
        const a = shown?.clockwise;
        setOrDel(o, 'turn', a ? clone(a) : undefined);
      }
    }, true);
  })];
  if (mode === 'same') {
    out.push(h('div', { style: { height: '10px' } }), actionEditor({
      caption: null, turning: true, tag: `${id}:same`,
      get: () => obj()?.turn,
      set: (a, structural, tag) => store((o) => {
        const was = muteFor(o.turn);
        setOrDel(o, 'turn', a);
        if (!pressMute) return;
        // A turn that sets a volume mutes it on a press, unless the press does something else.
        const now = muteFor(o.turn);
        if (!sameJson(was, now) && (o.press === undefined || sameJson(o.press, was))) setOrDel(o, 'press', now ? clone(now) : undefined);
      }, structural, tag),
    }));
    if (!brief) out.push(hint('Volume, app volume and scroll follow the direction you turn. Anything else happens on every notch.'));
  } else {
    out.push(h('div', { style: { height: '10px' } }));
    for (const [dir, label] of [['clockwise', labels[0]], ['anticlockwise', labels[1]]]) {
      out.push(actionEditor({
        caption: label, captionIcon: dir === 'clockwise' ? 'turn' : 'turnBack', tag: `${id}:${dir}`,
        get: () => obj()?.turn?.[dir],
        set: (a, structural, tag) => store((o) => {
          if (!o.turn || !isSplit(o.turn)) { const shown = obj()?.turn; o.turn = isSplit(shown) ? clone(shown) : {}; }
          setOrDel(o.turn, dir, a);
        }, structural, tag),
      }));
    }
    const t = obj()?.turn;
    if (!t || !t.clockwise || !t.anticlockwise) out.push(hint('Set both directions, or choose “Same both ways”.', true));
  }
  return out;
}

const sameJson = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/** What a press mutes under `turn`: the sound, an app or the mic, when the turn sets its
 * volume (the same action both ways); null for anything else. */
function muteFor(turn) {
  if (!turn || typeof turn !== 'object') return null;
  if (typeof turn.volume === 'number') return { media: 'mute' };
  if (typeof turn.mic === 'number') return { mic: 'mute' };
  const v = turn.app_volume;
  if (typeof v === 'number') return { app_volume: 'mute' };
  if (v && typeof v === 'object' && typeof v.step === 'number') return { app_volume: v.app ? { app: v.app, step: 'mute' } : 'mute' };
  return null;
}

/** What pressing a knob or the dial does. Under a turn that sets a volume it can simply mute
 * what the turn sets, or do something else. */
function pressEditor({ get, set, tag }) {
  const b = get() || {};
  const mute = muteFor(b.turn);
  const editor = actionEditor({ caption: null, tag, get: () => get()?.press, set });
  if (!mute) return [editor];
  // "Something else" stays picked while the mute still comes from the profile this is built on.
  const key = `${S.p}:${tag}`;
  S.pressOther ||= {};
  const on = sameJson(b.press, mute) && !S.pressOther[key];
  const what = mute.media ? 'the sound' : mute.mic ? 'the microphone' : 'the app whose volume it turns';
  return [
    h('div', { class: 'field' }, seg([['mute', 'Mute'], ['other', 'Something else']], on ? 'mute' : 'other', (v) => {
      S.pressOther[key] = v === 'other';
      set(v === 'mute' ? clone(mute) : undefined, true);
    })),
    on ? hint(`A press mutes ${what}, or unmutes it.`) : editor,
  ];
}

/** For a profile built on another: where what it leaves empty comes from. */
function baseNote() {
  const base = baseOf(P());
  return base ? h('div', { class: 'from-base' }, icon('link'),
    h('span', null, `Anything left empty here comes from “${base.name}”.`),
    h('button', { class: 'btn small', onclick: () => goToProfile(base.name, S.sel) }, `Open “${base.name}”`)) : null;
}

/** Profiles `p` could be built on: any other, except ones built on `p` (that would go round). */
function basesFor(p) {
  return S.doc.profiles.filter((q) => q !== p && !chainOf(q).includes(p));
}

function panelHead(title, sub, extra) {
  return h('div', { class: 'p-head' }, extra || null,
    h('div', { class: 't' }, h('h2', { class: 'p-title' }, title), sub ? h('div', { class: 'p-sub' }, sub) : null));
}

/* ------------------------------------------------------------------ panels */

/** What opens as a sheet over the hub, like a settings window, rather than under it. */
const SHEETS = [['general', 'General'], ['profile', 'Profile'], ['lighting', 'Lighting'], ['automatic', 'Automatic'], ['connections', 'Connections'], ['screens', 'Phone & Screen'], ['plugins', 'Plugins'], ['advanced', 'Advanced'], ['about', 'About']];

const isSheet = (sel) => SHEETS.some(([t]) => t === sel.t);

/** What the search in Settings knows: a page, one of its sections, and what's said in it. */
const FINDS = [
  ['general', 'Start-up', 'Profile when MisterHUB starts', 'Start with Windows', 'Start at sign-in'],
  ['general', 'Appearance', 'This window', 'Light', 'Dark', 'Language', 'Font for key titles'],
  ['general', 'Screensaver', 'When the hub is left alone', 'Dim', 'Clock', 'Picture'],
  ['general', 'Presses', 'Hold after', 'Second press within'],
  ['general', 'Hub', 'Rest while the PC is locked', 'Show on this PC’s screen', 'Warn when the base keeps the PC awake'],
  ['general', 'Sounds', 'Sounds play on', 'Keys to hold while a sound plays'],
  ['general', 'Weather', 'Place', 'Units'],
  ['profile', 'Profile', 'Name', 'Icon', 'Start MisterHUB in this profile', 'Delete profile'],
  ['profile', 'Follows these apps', 'During a call'],
  ['profile', 'Based on'],
  ['profile', 'Keys'],
  ['profile', 'In this profile'],
  ['lighting', 'Applies to', 'Every profile'],
  ['lighting', 'Effect', 'Breathing', 'Rainbow'],
  ['lighting', 'Color'],
  ['lighting', 'Brightness'],
  ['lighting', 'Status lights'],
  ['automatic', 'With no key pressed', 'When it starts', 'When it ends', 'The PC is locked', 'An app is using a microphone', 'Add an automatic action'],
  ['connections', 'OBS Studio', 'Address', 'Password'],
  ['connections', 'Streamlabs Desktop'],
  ['connections', 'Twitch'],
  ['connections', 'Discord'],
  ['connections', 'Home Assistant', 'Address'],
  ['connections', 'MIDI'],
  ['connections', 'Claude Code'],
  ['screens', 'On this screen'],
  ['screens', 'On a phone'],
  ['plugins', 'Installed', 'Browse plugins…', 'Add from a file…'],
  ['advanced', 'Scripts and AI assistants'],
  ['advanced', 'Backups'],
  ['advanced', 'Modules'],
  ['advanced', 'Config file', 'Open in Notepad', 'Reload from file'],
  ['about', 'Updates', 'Check for updates'],
  ['about', 'Help and ideas', 'Report a problem', 'Project page', 'Show the tour again'],
  ['about', 'License', 'Third-party notices'],
];

/** The settings that answer what's typed in the search, in place of the page. */
function showFound() {
  const panel = $('#panel');
  const q = isSheet(S.sel) ? (S.find || '').trim().toLowerCase().split(/\s+/).filter(Boolean) : [];
  panel.classList.toggle('finding', q.length > 0);
  panel.querySelector('.found')?.remove();
  if (!q.length) return;
  // In the window's language, and in English, which guides and forums use.
  const said = (t) => `${tr(t)} ${t}`.toLowerCase();
  const page = Object.fromEntries(SHEETS);
  const hits = FINDS.map(([t, title, ...more]) => {
    const all = [title, page[t], ...more].map(said).join(' ');
    if (!q.every((w) => all.includes(w))) return null;
    return { t, title, what: more.find((m) => q.some((w) => said(m).includes(w))), best: q.every((w) => said(title).includes(w)) ? 0 : 1 };
  }).filter(Boolean).sort((a, b) => a.best - b.best);
  panel.append(h('div', { class: 'found', role: 'region', 'aria-label': 'Settings found' }, hits.length ? hits.map((x) => h('button', { class: 'found-row', onclick: () => goToSetting(x.t, x.title) },
    h('b', null, x.title), h('small', null, page[x.t], x.what ? [' · ', x.what] : null)))
    : h('div', { class: 'lib-none' }, 'No setting has that name.')));
  panel.scrollTop = 0;
}

/** Open page `t` of Settings at its section `title`. */
function goToSetting(t, title) {
  select({ t });
  if (t === 'plugins') loadPlugins();
  // Headings are drawn in title case.
  const head = [...document.querySelectorAll('#panel .section > h3')].find((x) => x.textContent.toLowerCase() === tr(title).toLowerCase());
  const at = head?.parentElement;
  if (!at) return;
  at.scrollIntoView({ block: 'center' });
  at.classList.add('spot');
  setTimeout(() => at.classList.remove('spot'), 1800);
  at.querySelector('button, input, select, textarea, a[href]')?.focus({ preventScroll: true });
}

function renderPanel(reset = false) {
  const panel = $('#panel');
  if (!S.doc) return;
  const top = panel.scrollTop;
  const sel = S.sel;
  let kids;
  switch (sel.t) {
    case 'key': kids = keyPanel(sel.i); break;
    case 'keypad': kids = keypadPanel(); break;
    case 'base': kids = basePanel(); break;
    case 'dial': kids = dialPanel(); break;
    case 'knob': kids = knobPanel(sel.pos); break;
    case 'wheel': kids = wheelPanel(sel.side); break;
    case 'fader': kids = faderPanel(sel.n); break;
    case 'lighting': kids = lightingPanel(); break;
    case 'general': kids = generalPanel(); break;
    case 'automatic': kids = automaticPanel(); break;
    case 'connections': kids = connectionsPanel(); break;
    case 'screens': kids = screensPanel(); break;
    case 'plugins': kids = pluginsPanel(); break;
    case 'advanced': kids = advancedPanel(); break;
    case 'about': kids = aboutPanel(); break;
    case 'profile': kids = profilePanel(); break;
    default: kids = [];
  }
  const sheet = isSheet(sel);
  const cls = document.body.classList;
  // The picture of the hub goes to the Lighting page and back.
  const lights = sel.t === 'lighting';
  const resized = cls.contains('sheet') !== sheet || cls.contains('lights') !== lights;
  cls.toggle('sheet', sheet);
  cls.toggle('lights', lights);
  if (!lights && STAGE.parentElement !== $('.main')) $('.main').prepend(STAGE);
  renderSide();
  if (sheet) {
    const [head, ...rest] = [kids].flat(Infinity).filter(Boolean);
    S.find ||= '';
    if (!lights) kids = [h('div', { class: 'sheet-body' }, head, h('div', { class: 'sheet-cols' }, rest))];
    kids = [oneStop(h('div', { class: 'sheet-tabs', role: 'tablist' },
      SHEETS.map(([t, label]) => h('button', {
        role: 'tab', 'aria-selected': String(t === sel.t), class: t === sel.t ? 'on' : '',
        onclick: () => { select({ t }); if (t === 'plugins') loadPlugins(); },
      }, label)),
      h('div', { class: 'sheet-end' }, h('div', { class: 'lib-find set-find' }, icon('search'), h('input', {
        type: 'search', class: 'lib-search', placeholder: 'Find a setting', 'aria-label': 'Find a setting', spellcheck: 'false', value: S.find,
        oninput: (e) => { S.find = e.target.value; showFound(); },
        onkeydown: (e) => {
          if (e.key === 'Escape' && S.find) { e.stopPropagation(); e.target.value = S.find = ''; showFound(); }
          if (e.key === 'Enter' || e.key === 'ArrowDown') { const first = $('#panel .found button'); if (first) { e.preventDefault(); if (e.key === 'Enter') first.click(); else first.focus(); } }
        },
      })),
      h('button', { class: 'btn small sheet-done', onclick: () => select({ t: 'none' }) }, 'Done')))), kids];
  }
  keepFocus(panel, () => panel.replaceChildren(...[kids].flat(Infinity).filter(Boolean)));
  showFound();
  panel.scrollTop = reset ? 0 : top;
  if (resized) fitBoard();
}

const STAGE = $('#stage');

/** What the selected control is called, for its tab. */
function selName(s) {
  return { key: () => `Key ${s.i + 1}`, keypad: () => 'Keypad', base: () => 'Base', dial: () => 'Dial', knob: () => KNOBS[s.pos], wheel: () => WHEELS[s.side], fader: () => faderTitle(s.n) }[s.t]?.();
}

/** Beside the hub: the selected control's settings, or the list of actions or apps. */
function renderSide() {
  noteAt();
  const name = isSheet(S.sel) ? null : selName(S.sel);
  const list = !name || S.side === 'list';
  document.body.classList.toggle('listing', list);
  const now = list ? S.lib.tab : 'edit';
  const tab = (id, label) => h('button', {
    role: 'tab', class: id === now ? 'on' : '', 'aria-selected': String(id === now),
    onclick: () => {
      S.side = id === 'edit' ? 'edit' : 'list';
      if (id !== 'edit') S.lib.tab = id;
      if (id === 'apps') loadApps();
      renderSide();
      renderLibrary();
    },
  }, label);
  const tabs = $('#side-tabs');
  keepFocus(tabs, () => tabs.replaceChildren(...[name ? tab('edit', name) : null, tab('actions', 'Actions'), tab('apps', 'Apps')].filter(Boolean)));
  oneStop(tabs);
}

/** The base: how it stands, and the way to its lights. */
function basePanel() {
  return [
    panelHead('Base', 'What the modules plug into'),
    section('How it sits',
      field(null, seg([['horizontal', 'Lying flat'], ['vertical', 'Standing up']], orientation(), (v) => commit((d) => setOrDel(d, 'orientation', v === 'vertical' ? v : undefined), { panel: true }))),
      hint('The pictures on its keys and dial turn to match.')),
    section('Lighting', h('button', { class: 'btn small', onclick: () => select({ t: 'lighting', m: 'base' }) }, icon('light'), ' Base lighting')),
  ];
}

/** Settings most people never need, folded away. */
function moreOptions(kids) {
  const list = [kids].flat(Infinity).filter(Boolean);
  if (!list.length) return null;
  return h('details', { class: 'more-opts', open: S.moreOpen, ontoggle: (e) => { S.moreOpen = e.currentTarget.open; } },
    h('summary', null, 'More options'), h('div', { class: 'more-grid' }, list));
}

/** A key with a plugin action on the picture of the hub: the action's picture and title. */
function pluginKeyFace(pa) {
  const found = pluginAction(pa.action);
  if (!found) return h('span', { class: 'label missing' }, 'Plugin missing');
  const { action } = found;
  return h('span', { class: 'plugin-face', style: { backgroundImage: action.keyImage ? plainUrl(action.keyImage) : null } },
    action.title ? h('span', { class: 'label' }, action.title) : (action.keyImage ? null : h('span', { class: 'label' }, action.name)));
}

function keyPanel(i) {
  const p = P();
  const k = keyOf(p, i) || {};
  const pad = partOf(p, 'keypad') || {};
  const from = keyHas(k) ? inheritedFrom(k) : undefined;
  const base = baseOf(p);
  const underBase = !from && base && keyHas(keyOf(base, i)) ? base.name : null;
  const edit = (fn, structural = true, tag = null) => commit(() => fn(keyEnsure(P(), i)), { panel: structural, tag });
  const bg = k.color || pad.key_color || '#000000';
  const fg = k.text_color || pad.text_color || '#FFFFFF';
  const pf = faceParts(k);
  const live = liveOf(k.show);
  const preview = h('div', {
    class: `key key-preview${k.show ? '' : pf.cls}`,
    style: { backgroundColor: bg, color: fg, backgroundImage: k.image ? cssUrl(k.image) : null, ...(k.show ? {} : pf.style || {}) },
  }, k.show ? h('span', { class: 'label live' }, liveKeyKids(live?.[0] ?? 'clock', k.zone, liveLabel(k), minutesOf(k.action))) : pf.kids);
  const what = k.plugin ? (pluginAction(k.plugin.action)?.action.name || 'A plugin action')
    : live ? shows(live[1])
      : k.action ? describeAction(k.action) : 'Nothing yet: drag an action here from the list';
  const head = h('div', { class: 'p-head' },
    k.plugin ? h('div', { class: 'key key-preview' }, pluginKeyFace(k.plugin)) : preview,
    h('div', { class: 't' }, h('h2', { class: 'p-title' }, `Key ${i + 1}`), h('div', { class: 'p-sub' }, what)),
    keyHas(k) ? h('button', { class: 'btn small', title: 'Clear this key', onclick: () => clearKey(i) }, 'Clear') : null);
  if (!k.plugin) preview.append(pic(null, () => keyAsk(keyOf(P(), i), partOf(P(), 'keypad') || {}, { css: 72 })));
  const note = from
    ? h('div', { class: 'from-base' }, icon('link'),
      h('span', null, `From “${from}”. Change anything here and this key becomes this profile’s own.`),
      h('button', { class: 'btn small', onclick: () => goToProfile(from, { t: 'key', i }) }, `Open “${from}”`))
    : underBase
      ? h('div', { class: 'from-base' }, icon('link'),
        h('span', null, keyHas(k) ? `This profile’s own key, over the one in “${underBase}”.` : `Left empty here, over the key in “${underBase}”.`),
        h('button', { class: 'btn small', onclick: () => useBaseKey(i) }, `Use the key from “${underBase}”`))
      : null;
  const f = S.failed;
  const failed = f && f.key === i && f.profile === p.name && f.page === curPage()
    ? h('div', { class: 'key-failed', role: 'status' }, icon('warn'), h('span', null, h('b', null, 'It didn’t work the last time.'), ' ', f.text),
      h('button', { class: 'icon-btn', title: 'Dismiss', 'aria-label': 'Dismiss', onclick: () => { S.failed = null; renderPanel(); } }, icon('x'))) : null;
  const plugin = section('Plugin', pluginChooser({
    obj: () => keyOf(P(), i), ensure: () => keyEnsure(P(), i), forKeys: true,
    clear: (x) => { delete x.action; delete x.hold; delete x.double; delete x.show; },
  }));
  const look = k.plugin ? null : live
    ? section('Live tile',
      liveField(live[0], (v) => edit((kk) => { kk.show = v; if (v === 'claude') kk.action ||= { claude: 'open' }; tidySession(kk); if (v !== 'clock') delete kk.zone; if (v !== 'home') delete kk.entity; if (!LEVELS.has(v) || (kk.gauge === 'graph' && !LOADS.includes(v))) delete kk.gauge; }),
        k.zone, (z) => edit((kk) => setOrDel(kk, 'zone', z))),
      gaugeField(live[0], k.gauge, pad, (v) => edit((kk) => setOrDel(kk, 'gauge', v))),
      live[0] === 'claude' ? sessionField(k, i, edit) : null,
      live[0] === 'home' ? [
        entityField(k.entity, 'light.desk', (v) => edit((kk) => setOrDel(kk, 'entity', v))),
        field('Name', h('input', {
          type: 'text', value: k.label || '', placeholder: S.haEntities?.find((x) => x.id === k.entity)?.name || 'As Home Assistant calls it', 'aria-label': 'Name',
          oninput: (e) => edit((kk) => setOrDel(kk, 'label', e.target.value), false, `key${i}:label`),
        }))] : null,
      k.zone ? field('Place name', h('input', {
        type: 'text', value: k.label || '', placeholder: k.zone.replace(/ Standard Time$/, ''), 'aria-label': 'Place name',
        oninput: (e) => edit((kk) => setOrDel(kk, 'label', e.target.value), false, `key${i}:label`),
      })) : null,
      colorField({
        label: 'Background', value: k.color, inherit: pad.key_color || '#000000', tag: `key${i}:color`,
        set: (v, structural, tag) => edit((kk) => setOrDel(kk, 'color', v), structural, tag),
      }),
      h('button', { class: 'btn small', onclick: () => edit((kk) => { delete kk.show; delete kk.zone; delete kk.entity; tidySession(kk); }) }, 'Show a title instead'))
    : section('Look',
      field('Title', h('textarea', {
        rows: 2, value: k.label || '', placeholder: 'Text on the key', 'aria-label': 'Title',
        oninput: (e) => {
          edit((kk) => setOrDel(kk, 'label', e.target.value), false, `key${i}:label`);
          preview.replaceChildren(...faceParts({ ...k, label: e.target.value }).kids.filter(Boolean), preview.querySelector('img.pic'));
        },
      })),
      appIconField(k, edit),
      iconField({
        label: k.app_icon ? 'Icon without the app' : 'Icon', value: k.icon,
        set: (v) => edit((kk) => { if (v?.startsWith('app:')) kk.app_icon = v.slice(4); else setOrDel(kk, 'icon', v); }),
      }),
      layoutFields(k, edit),
      colorField({
        label: 'Background', value: k.color, inherit: pad.key_color || '#000000', tag: `key${i}:color`,
        set: (v, structural, tag) => edit((kk) => setOrDel(kk, 'color', v), structural, tag),
      }));
  const action = k.plugin ? plugin : section('When pressed', actionEditor({
    caption: null, tag: `key${i}:action`,
    get: () => keyOf(P(), i)?.action, set: (a, s, t) => edit((kk) => {
      // Again and again was for what it did: not every action should be.
      if (actionType(a) !== actionType(kk.action)) delete kk.repeat;
      setOrDel(kk, 'action', a);
      if (a?.claude === 'allow') delete kk.confirm; tidySession(kk); }, s, t),
    press: !k.toggle,
  }), live ? null : markFields(k, edit), live?.[0] === 'claude' ? null : sessionField(k, i, edit), (k.action || k.confirm) && k.action?.claude !== 'allow' ? h('div', { class: 'field' },
    toggle('Ask before it does it', !!k.confirm, (on) => edit((kk) => setOrDel(kk, 'confirm', on ? true : undefined))),
    hint('The first press only shows “Press again”; a second one within 4 seconds does it. For things such as ending a stream.')) : null);
  return [
    head, note, failed, action, look,
    moreOptions([
      k.plugin ? null : section('Hold and press twice', holdEditors({
        id: `key${i}`, get: () => keyOf(P(), i),
        set: (f, a, s, t) => edit((kk) => { setOrDel(kk, f, a); tidySession(kk); }, s, t),
        first: repeatField(k, edit),
      })),
      k.plugin || k.show ? null : section('Title and picture',
        field('Title size', h('select', {
          'aria-label': 'Title size',
          onchange: (e) => edit((kk) => setOrDel(kk, 'label_size', e.target.value ? Number(e.target.value) : undefined)),
        }, [['', 'As large as fits'], ...LABEL_SIZES.map((n) => [String(n), `${n} px`])].map(([v, l]) => h('option', { value: v, selected: String(k.label_size ?? '') === v }, l))),
        hint('Press Enter in the title for a second line. The key is 72 px across.')),
        colorField({
          label: 'Text color', value: k.text_color, inherit: pad.text_color || '#FFFFFF', tag: `key${i}:text`,
          set: (v, structural, tag) => edit((kk) => setOrDel(kk, 'text_color', v), structural, tag),
        }),
        k.icon ? colorField({
          label: 'Icon color', value: k.icon_color, inherit: fg, tag: `key${i}:icon`,
          set: (v, structural, tag) => edit((kk) => setOrDel(kk, 'icon_color', v), structural, tag),
        }) : null,
        imageField({ label: 'Picture', value: k.image, set: (v) => edit((kk) => setOrDel(kk, 'image', v)) }),
        k.image ? field(null, seg([['fill', 'Fill the key'], ['fit', 'Whole picture']], k.image_fit || 'fill',
          (v) => edit((kk) => setOrDel(kk, 'image_fit', v === 'fill' ? undefined : v)))) : null,
        hint('A GIF plays on the key.')),
      k.plugin || k.show || k.action?.claude === 'allow' ? null : toggleSection(i, k, bg, fg, edit),
      k.plugin || k.show ? null : looksSection(i, k, bg, fg, edit),
      k.plugin ? null : plugin,
    ]),
  ];
}

/** What a level is drawn as on its key. A style draws rings unless told otherwise. */
function gaugeField(name, value, pad, set) {
  if (!LEVELS.has(name)) return null;
  const styled = (pad.style || 'classic') !== 'classic';
  const ways = [styled ? null : ['', 'Number'], ['ring', 'Ring'], LOADS.includes(name) ? ['graph', 'Graph'] : null].filter(Boolean);
  if (ways.length < 2) return null;
  return field('Drawn as', seg(ways, value || (styled ? 'ring' : ''), (v) => set(v === (styled ? 'ring' : '') ? undefined : v)),
    value === 'graph' ? hint('The line is the last 40 seconds.') : null);
}

/** Hold and press-twice editors for something that can be pressed. */
/** How often a key does its action again while it's held, in milliseconds. */
const REPEATS = [['', 'It acts once'], ['500', 'Again and again, slowly'], ['200', 'Again and again'], ['75', 'Again and again, fast']];
/** Whether a key acts again while it's held: only one with nothing else to do then. */
function repeatField(k, edit) {
  const a = k.action;
  if (!a || k.hold || k.double || k.toggle || k.confirm || a.hold_keys !== undefined || a.claude !== undefined) return null;
  const own = k.repeat && !REPEATS.some(([v]) => v === String(k.repeat)) ? [[String(k.repeat), `Every ${k.repeat} ms`]] : [];
  return field('While it’s down', dropdown('While it’s down', [...REPEATS, ...own], String(k.repeat ?? ''),
    (v) => edit((kk) => setOrDel(kk, 'repeat', v ? Number(v) : undefined))),
  hint('For louder and quieter, brightness, undo or scrolling: hold the key instead of pressing it over and over.'));
}
function holdEditors({ id, get, set, first }) {
  const b = get() || {};
  // A key that repeats has nothing else for when it's held.
  if (first && b.repeat) return [first];
  return [
    first,
    actionEditor({
      caption: 'When held', captionIcon: 'press', tag: `${id}:hold`,
      get: () => get()?.hold, set: (a, s, t) => set('hold', a, s, t),
    }),
    actionEditor({
      caption: 'When pressed twice', captionIcon: 'press', tag: `${id}:double`,
      get: () => get()?.double, set: (a, s, t) => set('double', a, s, t),
    }),
    hint(b.double
      ? 'A short press now waits a moment to see if a second one follows. The times are under Settings › General.'
      : b.hold ? 'A short press now acts when you let go. The hold time is under Settings › General.'
        : 'With nothing held or pressed twice, a press acts the moment it goes down.'),
  ];
}
/** A key's second state, which makes it a toggle key. */
function toggleSection(i, k, bg, fg, edit) {
  const t = k.toggle;
  const editT = (fn, structural = true, tag = null) => edit((kk) => { kk.toggle ||= {}; fn(kk.toggle); }, structural, tag);
  return section('Toggle',
    field(null, seg([['off', 'One state'], ['on', 'Two states']], t ? 'on' : 'off',
      (m) => edit((kk) => setOrDel(kk, 'toggle', m === 'on' ? { color: '#C62828' } : undefined)))),
    t ? [
      hint('Each press runs the action of the state the key is in, then switches to the other state, which the key then looks like. Hold and press twice stay the same in both.'),
      field('Label', h('textarea', {
        rows: 2, value: t.label || '', placeholder: k.label || 'Text on the key', 'aria-label': 'Label in the second state',
        oninput: (e) => editT((tt) => setOrDel(tt, 'label', e.target.value), false, `key${i}:toggle:label`),
      })),
      colorField({
        label: 'Background', value: t.color, inherit: bg, tag: `key${i}:toggle:color`,
        set: (v, structural, tag) => editT((tt) => setOrDel(tt, 'color', v), structural, tag),
      }),
      colorField({
        label: 'Text color', value: t.text_color, inherit: fg, tag: `key${i}:toggle:text`,
        set: (v, structural, tag) => editT((tt) => setOrDel(tt, 'text_color', v), structural, tag),
      }),
      imageField({ label: 'Picture', value: t.image, set: (v) => editT((tt) => setOrDel(tt, 'image', v)) }),
      iconField({ value: t.icon, set: (v) => editT((tt) => setOrDel(tt, 'icon', v)) }),
      t.icon || k.icon ? colorField({
        label: 'Icon color', value: t.icon_color, inherit: k.icon_color || fg, tag: `key${i}:toggle:icon`,
        set: (v, structural, tag) => editT((tt) => setOrDel(tt, 'icon_color', v), structural, tag),
      }) : null,
      actionEditor({
        caption: 'When pressed in this state', captionIcon: 'press', tag: `key${i}:toggle:action`,
        get: () => keyOf(P(), i)?.toggle?.action, set: (a, s, tg) => editT((tt) => setOrDel(tt, 'action', a), s, tg),
      }),
      hint('Left at Nothing, a press does the key’s own action in this state too.'),
    ] : null);
}

/** Other looks a key takes while something is going on. */
function looksSection(i, k, bg, fg, edit) {
  const looks = k.looks || [];
  const editL = (j, fn, structural = true, tag = null) => edit((kk) => fn(kk.looks[j]), structural, tag);
  return section('Changes with',
    hint('The key can look different while something is going on: the microphone is muted, an app is in front, it’s evening, or the PC is busy. The first look that applies wins, and what it leaves out stays as above.'),
    looks.map((l, j) => h('div', { class: 'look' },
      h('div', { class: 'look-head' },
        h('select', {
          'aria-label': `Look ${j + 1}: when`,
          onchange: (e) => editL(j, (x) => { x.when = newWhen(e.target.value); }),
        }, WHEN.filter(([w]) => w !== 'always').map(([w, text]) => h('option', { value: w, selected: w === whenKind(l.when) }, text))),
        h('button', {
          class: 'icon-btn', title: 'Remove this look', 'aria-label': `Remove look ${j + 1}`,
          onclick: () => edit((kk) => { kk.looks.splice(j, 1); if (!kk.looks.length) delete kk.looks; }),
        }, icon('x'))),
      whenFields(l.when, `Look ${j + 1}`, `key${i}:look${j}:when`, (w, structural, tag) => editL(j, (x) => { x.when = w; }, structural, tag)),
      field('Label', h('input', {
        type: 'text', value: l.label ?? '', placeholder: k.label || 'As above', 'aria-label': `Look ${j + 1}: label`,
        oninput: (e) => editL(j, (x) => setOrDel(x, 'label', e.target.value), false, `key${i}:look${j}:label`),
      })),
      iconField({ value: l.icon, set: (v) => editL(j, (x) => setOrDel(x, 'icon', v)) }),
      colorField({
        label: 'Background', value: l.color, inherit: bg, tag: `key${i}:look${j}:color`,
        set: (v, structural, tag) => editL(j, (x) => setOrDel(x, 'color', v), structural, tag),
      }),
      colorField({
        label: 'Text color', value: l.text_color, inherit: fg, tag: `key${i}:look${j}:text`,
        set: (v, structural, tag) => editL(j, (x) => setOrDel(x, 'text_color', v), structural, tag),
      }),
      l.icon || k.icon ? colorField({
        label: 'Icon color', value: l.icon_color, inherit: k.icon_color || fg, tag: `key${i}:look${j}:icon`,
        set: (v, structural, tag) => editL(j, (x) => setOrDel(x, 'icon_color', v), structural, tag),
      }) : null,
      imageField({ label: 'Picture', value: l.image, set: (v) => editL(j, (x) => setOrDel(x, 'image', v)) }))),
    h('button', {
      class: 'btn small',
      onclick: () => edit((kk) => { (kk.looks ||= []).push({ when: 'mic_muted', color: '#C62828' }); }),
    }, 'Add a look'));
}

const LABEL_SIZES = [10, 12, 14, 16, 18, 20, 24, 28, 32, 40];

/* ------------------------------------------------------------------ icons */

/** The icons the picker offers: the common ones, and Tabler's. */
async function iconList() {
  if (!S.icons) {
    S.icons = await MH.call('icons').catch(() => null);
    iconFonts();
  }
  return S.icons;
}

/** The Tabler fonts for the page. */
function iconFonts() {
  if (!S.icons) return;
  S.tablerCodes = { outline: new Map(S.icons.outline || []), filled: new Map(S.icons.filled || []) };
  if ($('#tabler-fonts')) return;
  document.head.append(h('style', { id: 'tabler-fonts' },
    "@font-face{font-family:'mh-tabler';src:url('/icons/tabler-icons.ttf')}"
    + "@font-face{font-family:'mh-tabler-filled';src:url('/icons/tabler-icons-filled.ttf')}"));
}

/** The system's icon font. Other systems get theirs here when MisterHUB runs on them. */
const SYSTEM_ICONS = "'Segoe Fluent Icons', 'Segoe MDL2 Assets'";

/** How the page draws icon `name`: a font and a character, or null when it can't. */
function iconGlyph(name) {
  if (!name || !S.icons) return null;
  const t = /^tabler(-filled)?:(.+)$/.exec(name);
  if (t) {
    const code = S.tablerCodes?.[t[1] ? 'filled' : 'outline'].get(t[2]);
    return code ? { font: t[1] ? 'mh-tabler-filled' : 'mh-tabler', ch: String.fromCodePoint(parseInt(code, 16)) } : null;
  }
  const c = S.icons.common.find((x) => x.name === name);
  return c ? { font: SYSTEM_ICONS, ch: String.fromCodePoint(parseInt(c.windows, 16)) } : null;
}

/** Whether the profile being edited draws its keys in a style, with the solid icons. */
const styled = () => !!S.doc && (partOf(P(), 'keypad')?.style || 'classic') !== 'classic';

/** The paths of MisterHUB's own solid drawing of icon `name`, if it has one (icons.rs, Solid::of). */
const solidPaths = (name) => S.icons?.common.find((x) => x.name === name)?.solid
  || S.icons?.drawn?.[name]
  || (name?.startsWith('tabler:') ? S.icons?.common.find((x) => x.tabler === name.slice(7))?.solid : null);

/** One of the solid icons a style draws, from its paths (icons.rs, Solid). */
function solidIcon([fill, stroke, cut, slash], color) {
  const id = `cut${solidIcon.n = (solidIcon.n || 0) + 1}`;
  const line = (d, w, c = 'currentColor') => (d ? `<path d="${d}" fill="none" stroke="${c}" stroke-width="${w}"/>` : '');
  const holes = line(cut, 3, '#000') + line(slash, 8.5, '#000');
  const t = document.createElement('template');
  t.innerHTML = `<svg class="icon-glyph solid" viewBox="0 0 32 32" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${
    holes ? `<mask id="${id}" maskUnits="userSpaceOnUse" x="0" y="0" width="32" height="32"><path d="M0 0h32v32H0z" fill="#fff"/>${holes}</mask><g mask="url(#${id})">` : '<g>'}${
    fill ? `<path d="${fill}" fill="currentColor" fill-rule="evenodd"/>` : ''}${line(stroke, 3.2)}</g>${line(slash, 3.2)}</svg>`;
  const el = t.content.firstChild;
  if (color) el.style.color = color;
  return el;
}

/** The file of an icon that's someone's own picture (`picture:logos/mine.png`), or null. */
const PICTURE = 'picture:';
const ownPicture = (name) => (name?.startsWith(PICTURE) ? name.slice(PICTURE.length) : null);

/** Icon `name` as the keys of the profile being edited show it. */
function iconEl(name, color) {
  const own = ownPicture(name);
  if (own) return h('img', { class: 'icon-glyph icon-own', src: fileUrl(own), alt: '', draggable: 'false' });
  const solid = styled() && solidPaths(name);
  if (solid) return solidIcon(solid, color);
  const g = iconGlyph(name);
  // Other icons made of lines get thicker ones, to go with the solid icons.
  return g ? h('span', { class: `icon-glyph${styled() && g.font === 'mh-tabler' ? ' thicker' : ''}`, 'aria-hidden': 'true', style: { fontFamily: g.font, color: color || null } }, g.ch) : null;
}

/** Where a title goes on a key with an icon, and on one without. */
const TITLE_WITH_ICON = [
  ['bottom', 'Below the icon'], ['top', 'Above the icon'],
  ['over_top', 'Over the icon, at the top'], ['middle', 'Over the icon, in the middle (faded)'], ['over_bottom', 'Over the icon, at the bottom'],
];
const TITLE_ALONE = [['top', 'Top'], ['middle', 'Middle'], ['bottom', 'Bottom']];

/** The installed app whose own icon a key shows, if it names one. */
function appIconField(k, edit) {
  if (!k.app_icon) return null;
  const here = S.apps ? S.apps.some((a) => a.name.toLowerCase() === k.app_icon.toLowerCase() || a.program?.toLowerCase() === k.app_icon.toLowerCase()) : true;
  return field('App icon',
    h('div', { class: 'image-field' },
      h('div', { class: 'thumb icon-thumb' }, h('img', { class: 'app-thumb', src: appIconUrl(k.app_icon), alt: '', onerror: (e) => e.target.replaceWith(icon('image')) })),
      h('div', { class: 'path' }, `${k.app_icon}’s own icon`,
        h('div', { class: 'hint' }, here ? 'Read from Windows. On a PC without the app, the key shows its other icon.' : `${k.app_icon} isn’t installed here, so the key shows its other icon.`)),
      h('button', { class: 'icon-btn', title: 'Don’t use the app’s icon', 'aria-label': 'Don’t use the app’s icon', onclick: () => edit((kk) => { delete kk.app_icon; }) }, icon('x'))));
}

/** Whether `run` has the app `name` itself open something, such as a page: it does that on each
 * press. What only starts the app has words after it, too, but is another program. */
function handsIt(run, name) {
  if (!Array.isArray(run) || run.length < 2) return false;
  const plain = (s) => String(s || '').split(/[\\/]/).pop().replace(/\.exe$/i, '').toLowerCase();
  const app = (S.apps || []).find((a) => plain(a.name) === plain(name));
  return [plain(name), plain(app?.program)].includes(plain(run[0]));
}

/** For a key that shows an app: whether it marks the app as open, and closes it when held.
 * For one that does something in OBS or the like: whether it marks that as on. */
function markFields(k, edit) {
  const home = k.action?.home_assistant;
  const does = home ? (home.entity && !/^(scene|button|input_button)\./.test(home.entity) ? home : undefined) : Object.keys(FOLLOWED).map((s) => k.action?.[s]).find((v) => v !== undefined);
  if (does !== undefined && !k.running) {
    if (AT_ONCE.includes(twitchKind(does)) || k.looks?.length || k.toggle) return null;
    return h('div', { class: 'field' }, toggle('Dot while it’s on', k.dot !== false, (on) => edit((kk) => setOrDel(kk, 'dot', on ? undefined : false))),
      hint('In the corner of the key, on the hub: red for what’s on air, recording or muted, green for the rest.'));
  }
  const name = k.app_icon ? appName(k.app_icon) : k.running;
  if (!name) return null;
  const closes = k.hold?.close !== undefined;
  return [
    h('div', { class: 'field' }, toggle('Dot while it’s open', k.running, (on) => edit((kk) => setOrDel(kk, 'running', on ? name : undefined))),
      hint('A green dot in the corner of the key, on the hub.')),
    S.os !== 'windows' || !k.running || k.action?.run === undefined || handsIt(k.action.run, k.running) ? null : h('div', { class: 'field' },
      toggle('Bring it forward when it’s open', !k.start_again, (on) => edit((kk) => setOrDel(kk, 'start_again', on ? undefined : true))),
      hint('Pressed again, it goes to the app’s next window. Off, each press starts the app again.')),
    k.hold && !closes ? null : toggle('Hold to close it', closes, (on) => edit((kk) => setOrDel(kk, 'hold', on ? { close: name } : undefined))),
  ];
}

/** What a key shows (icon, title or both) and where its title goes. */
function layoutFields(k, edit) {
  if (!k.label && !k.icon && !k.app_icon) return null;
  const both = (k.icon || k.app_icon) && k.label;
  const display = both ? k.display || 'both' : 'both';
  const showField = both ? field('Show', seg([['both', 'Icon and title'], ['icon', 'Icon only'], ['label', 'Title only']], display,
    (v) => edit((kk) => setOrDel(kk, 'display', v === 'both' ? undefined : v)))) : null;
  if (!k.label || display === 'icon') return showField;
  const withIcon = (k.icon || k.app_icon) && display !== 'label';
  const choices = withIcon ? TITLE_WITH_ICON : TITLE_ALONE;
  const now = k.label_position || (withIcon ? 'bottom' : 'middle');
  // A position from the other list (over the icon, without one): show the nearest.
  const shown = choices.some(([v]) => v === now) ? now : now === 'over_top' ? 'top' : now === 'over_bottom' ? 'bottom' : 'middle';
  const auto = withIcon ? 'bottom' : 'middle';
  const where = withIcon
    ? field('Title position', h('select', {
      'aria-label': 'Where the title goes',
      onchange: (e) => edit((kk) => setOrDel(kk, 'label_position', e.target.value === auto ? undefined : e.target.value)),
    }, choices.map(([v, l]) => h('option', { value: v, selected: v === shown }, l))))
    : field('Title position', seg(choices, shown, (v) => edit((kk) => setOrDel(kk, 'label_position', v === auto ? undefined : v))));
  return [showField, where];
}

/** A key's icon and label laid out as the hub lays them, and the classes that place them. */
function faceParts(k) {
  // Icon only or title only, when the key has an icon to choose between.
  const hasIcon = !!(k?.icon || k?.app_icon);
  const display = hasIcon ? k?.display : undefined;
  let ic = null;
  if (hasIcon && display !== 'label') {
    const glyph = k.icon ? iconEl(k.icon, k.icon_color) : null;
    // The app's own icon where it's installed; the key's icon where it isn't.
    ic = k.app_icon ? h('img', {
      class: 'icon-pic', src: appIconUrl(k.app_icon), alt: '', draggable: 'false',
      onerror: (e) => { if (glyph) e.target.replaceWith(glyph); else e.target.remove(); },
    }) : glyph;
  }
  const label = k?.label && display !== 'icon' ? h('span', { class: 'label' }, raw(k.label)) : null;
  const pos = k?.label_position || (ic ? 'bottom' : 'middle');
  // On its own, or with its title laid over it, the icon fills the key.
  const full = ic && (!label || ['middle', 'over_top', 'over_bottom'].includes(pos));
  return {
    cls: ` face pos-${pos}${ic ? ' has-icon' : ''}${full ? ' icon-full' : ''}${k?.image_fit === 'fit' ? ' fit' : ''}`,
    style: k?.label_size ? { '--ls': k.label_size } : null,
    kids: [ic, label],
  };
}

function iconField({ label = 'Icon', value, set, apps = true }) {
  const shown = value ? iconEl(value) : null;
  return field(label,
    h('div', { class: 'image-field' },
      h('div', { class: 'thumb icon-thumb' }, shown || icon(value ? 'x' : 'image')),
      h('div', { class: 'path' }, ownPicture(value) ? raw(ownPicture(value)) : value || 'None'),
      h('button', {
        class: 'btn small',
        onclick: async () => { const v = await pickIcon(value, apps); if (v) set(v); },
      }, value ? 'Change…' : 'Choose…'),
      value ? h('button', { class: 'icon-btn', title: 'No icon', 'aria-label': 'No icon', onclick: () => set(undefined) }, icon('x')) : null));
}

/** The icon picker: the common icons, Tabler's, someone's own picture, and (for a key) the apps'. */
async function pickIcon(current, apps = true) {
  const list = await iconList();
  if (!list) { toast('Couldn’t list the icons.'); return null; }
  let tab = current?.startsWith('tabler-filled:') ? 'filled' : current?.startsWith('tabler:') ? 'outline' : 'common';
  loadApps();
  let q = '';
  const picked = await modal({
    title: 'Choose an icon',
    wide: true,
    buttons: [{ label: 'Cancel', value: null }, { label: 'My own picture…', value: PICTURE }],
    body: (done) => {
      const tabs = h('div');
      const grid = h('div', { class: 'icon-grid' });
      const search = h('input', {
        type: 'search', class: 'lib-search', placeholder: 'Search, such as mic or play', 'aria-label': 'Search icons',
        oninput: (e) => { q = e.target.value.trim().toLowerCase(); draw(); },
      });
      const draw = () => {
        keepFocus(tabs, () => tabs.replaceChildren(seg([['common', 'Common'], ['outline', 'Tabler'], ['filled', 'Tabler filled'], ...(apps ? [['apps', 'Apps']] : [])], tab, (v) => { tab = v; draw(); })));
        if (tab === 'apps') {
          const hits = (S.apps || []).filter((a) => !q || a.name.toLowerCase().includes(q));
          grid.replaceChildren(...(hits.length ? hits.map((a) => h('button', {
            class: 'icon-choice', title: a.name, onclick: () => done(`app:${a.name}`),
          }, h('img', { class: 'app-thumb', src: appIdIconUrl(a.id), alt: '', loading: 'lazy' }), h('small', null, raw(a.name))))
            : [h('div', { class: 'more' }, S.apps ? 'No app has that name.' : 'Looking for apps…')]));
          return;
        }
        const items = tab === 'common'
          ? S.icons.common.map((c) => [c.name, c.name])
          : (S.icons[tab] || []).map(([n]) => [`tabler${tab === 'filled' ? '-filled' : ''}:${n}`, n]);
        const hits = items.filter(([, n]) => !q || n.includes(q));
        const shown = hits.slice(0, 240);
        grid.replaceChildren(...[
          ...shown.map(([value, n]) => h('button', {
            class: `icon-choice${value === current ? ' on' : ''}`, title: n,
            onclick: () => done(value),
          }, iconEl(value), h('small', null, raw(n)))),
          hits.length > shown.length ? h('div', { class: 'more' }, `${hits.length - shown.length} more: type to narrow them down.`) : null,
          hits.length ? null : h('div', { class: 'more' }, 'No icon has that name.'),
        ].filter(Boolean));
      };
      draw();
      setTimeout(() => search.focus(), 0);
      return h('div', { class: 'icon-picker' }, tabs, h('div', { class: 'lib-find' }, icon('search'), search), grid,
        tab === 'common' ? h('div', { class: 'hint' }, 'Common icons use this computer’s own icon font, and Tabler’s where it has none.') : null,
        apps ? h('div', { class: 'hint' }, 'Apps: an installed app’s own icon, read from Windows. The key keeps its other icon for PCs without the app.') : null,
        h('div', { class: 'hint' }, 'My own picture: a logo or any PNG, JPG or GIF. One with a see-through background looks best.'));
    },
  });
  if (picked !== PICTURE) return picked;
  const file = await MH.call('pickImage').catch(() => null);
  return file ? PICTURE + file : null;
}

/* ------------------------------------------------------------------ copying keys */

/** What a key shows, as opposed to what it does. */
const LOOK = ['entity', 'label', 'color', 'text_color', 'image', 'show', 'icon', 'icon_color', 'app_icon', 'display', 'label_position', 'label_size', 'image_fit', 'looks', 'running', 'start_again', 'dot', 'zone', 'session'];

/** A key as it can go on another key: without its place, and its plugin actions with ids of
 * their own. */
function keyCopy(k) {
  const c = clone(k);
  delete c.key;
  return freshPlugins(c);
}

function copyKey(i) {
  const k = keyOf(P(), i);
  if (!keyHas(k)) { toast('This key does nothing yet: there is nothing to copy.'); return false; }
  S.clip = keyCopy(k);
  toast(`Key ${i + 1} copied.`);
  return true;
}

function pasteKey(i, lookOnly = false) {
  if (!S.clip) { toast('Copy a key first (right-click it, or Ctrl+C).'); return; }
  const from = keyCopy(S.clip);
  commit(() => {
    const p = P();
    if (lookOnly) {
      const k = keyEnsure(p, i);
      for (const f of LOOK) setOrDel(k, f, from[f]);
    } else {
      putKey(p, i, { key: i, ...from });
    }
  }, { panel: true });
}

/** Empty the key. Over a base with a key there, it stays empty rather than showing that one. */
function clearKey(i, n = curPage()) {
  commit(() => {
    const p = P();
    const base = baseOf(p);
    putKey(p, i, base && keyHas(keyOf(base, i, n)) ? { key: i } : null, n);
  }, { panel: true });
}

/** Drop this profile's own key, so its base's shows again. */
function useBaseKey(i) {
  commit(() => putKey(P(), i, null), { panel: true });
}

/** Show another profile, with `sel` picked. */
function goToProfile(name, sel) {
  const j = S.doc.profiles.findIndex((q) => q.name === name);
  if (j < 0) return;
  S.p = j;
  S.hubProfile = null;
  S.sel = sel || { t: 'none' };
  renderAll();
  showPicked();
}

/** A key was dragged onto key `i` of the page open, maybe from another page of the profile. */
function dropKey(from, i) {
  const to = curPage();
  // The hub may have gone over to another profile meanwhile.
  if (from.profile !== P().name) return;
  if (from.page === to) { if (from.i !== i) swapKeys(from.i, i); return; }
  commit(() => {
    const p = P();
    if (baseOf(p)) { keyEnsure(p, from.i, from.page); keyEnsure(p, i, to); }
    const [a, b] = [ownKey(p, from.i, from.page), ownKey(p, i, to)];
    putKey(p, from.i, b ? { ...b, key: from.i } : null, from.page);
    putKey(p, i, a ? { ...a, key: i } : null, to);
  }, { panel: true });
  select({ t: 'key', i });
}

/** Swap two keys (dragging one onto the other); onto an empty key, that's a move. */
function swapKeys(a, b) {
  commit(() => {
    // Keys from a base move as this profile's own, leaving their place empty.
    if (baseOf(P())) { keyEnsure(P(), a); keyEnsure(P(), b); }
    for (const k of pageKeys(P(), curPage()) || []) {
      if (k.key === a) k.key = b;
      else if (k.key === b) k.key = a;
    }
  }, { panel: true });
  select({ t: 'key', i: b });
}

function keyMenu(i, anchor) {
  const has = keyHas(keyOf(P(), i));
  showMenu(anchor, [
    ['Copy\tCtrl+C', () => copyKey(i)],
    ['Cut\tCtrl+X', () => { if (copyKey(i)) clearKey(i); }],
    ...(S.clip ? [['Paste\tCtrl+V', () => pasteKey(i)], ['Paste look only\tCtrl+Shift+V', () => pasteKey(i, true)]] : []),
    ...(has ? [['Save as an action…', () => saveAsAction({ t: 'key', i })]] : []),
    ...(has ? ['-', ['Clear\tDelete', () => clearKey(i), 'danger']] : []),
  ]);
}

/** Replace every key of this profile with another profile's. */
function copyKeysFrom(name) {
  const found = S.doc.profiles.find((q) => q.name === name);
  if (!found) return;
  const src = view(found, 0);
  commit(() => {
    const p = P();
    setPageKeys(p, src.keys.filter(keyHas).map((k) => ({ key: k.key, ...keyCopy(k) })));
    if (src.keypad) p.keypad = clone(src.keypad); else delete p.keypad;
  }, { panel: true });
  toast(`Keys copied from “${name}”. Undo (Ctrl+Z) puts these back.`);
}

/** Picks a live reading; a clock can be set to another time zone (`zone`, `setZone`). */
/** A drop-down of `options` ([value, title] each) with `now` picked. */
const dropdown = (label, options, now, set) => h('select', { 'aria-label': label, onchange: (e) => set(e.target.value) },
  options.map(([v, title]) => h('option', { value: v, selected: v === now }, title)));

function liveField(value, set, zone, setZone, dial = false) {
  return [field('Reading', h('select', { 'aria-label': 'Live reading', onchange: (e) => set(e.target.value) },
    LIVE.filter(([v]) => !dial || !KEYS_ONLY.includes(v)).map(([v, label]) => h('option', { value: v, selected: v === value }, label)))),
  value === 'clock' && setZone ? zoneField(zone, setZone) : null,
  hint({
    clock: 'The time and date, the way Windows shows them.',
    volume: 'The master volume, with a bar for the level.',
    app_volume: 'The volume of whichever app is in front, by name.',
    cpu: 'How busy the processor is, every second.',
    ram: 'How much memory is in use.',
    gpu: 'How busy the graphics card is.',
    now_playing: 'The cover of what is playing in any app that shows in Windows’ media controls, or its title.',
    mic: 'The default microphone’s level, dimmed with MIC OFF while it’s muted.',
    timer: 'The countdown a Timer action starts. It says DONE for a minute when the time is up.',
    weather: 'The temperature and sky now at the place set under Settings › General, from Open-Meteo.',
    cpu_temp: 'Needs LibreHardwareMonitor running with its web server on (Options › Remote Web Server › Run).',
    claude: S.doc.claude?.enabled ? 'Blue while it works, amber when it needs you, green when it’s done, red when something went wrong.' : 'Connect Claude Code under Settings › Connections first.',
    home: S.doc.home_assistant ? 'A temperature, how bright a light is, whether a door is open: read every two seconds.' : 'Set up Home Assistant under Settings › Connections first.',
    gpu_temp: 'From LibreHardwareMonitor\u2019s web server, or for an NVIDIA card from its own driver.',
  }[value] || '')];
}

/** A Windows time zone for a clock, or this PC's own. The list comes from Windows. */
function zoneField(zone, set) {
  if (!S.zones) {
    S.zones = [];
    MH.call('timeZones').then((list) => { S.zones = list || []; if (!busy()) renderPanel(); }).catch(() => {});
  }
  const options = [['', 'This PC\u2019s time zone'], ...S.zones.map((z) => [z.key, z.name])];
  if (zone && !S.zones.some((z) => z.key === zone)) options.push([zone, zone]);
  return [field('Time zone', h('select', { 'aria-label': 'Time zone', onchange: (e) => set(e.target.value || undefined) },
    options.map(([v, label]) => h('option', { value: v, selected: v === (zone || '') }, label)))),
  zone ? hint('The key\u2019s label, if it has one, names the place under the time.') : null];
}

/** How a profile's keys are drawn: the config's `style`, its name and what it is. */
const STYLES = [
  ['gradient', 'Soft gradient', 'Shaded colors and solid icons.'],
  ['solid', 'Solid', 'Flat colors and solid icons.'],
  ['glow', 'Glow', 'Black keys, with icons that shine in the key’s color.'],
  ['classic', 'Classic', 'Thin icons, as keys were before there were styles.'],
];
/** `style` on profile `p`: classic is no style, unless the profile it's built on has one. */
function putStyle(p, style) {
  p.keypad ||= {};
  delete p.keypad.style;
  if ((partOf(p, 'keypad')?.style || 'classic') !== style) p.keypad.style = style;
  if (!Object.keys(p.keypad).length) delete p.keypad;
}
/** A new profile's keypad, in the style of the profile on show. */
function sameStyle() {
  const style = partOf(P(), 'keypad')?.style || 'classic';
  return style === 'classic' ? {} : { keypad: { style } };
}

/** The style of the profile's keys, each shown on three of its own. */
function styleSection(pad) {
  const now = pad.style || 'classic';
  const own = view(P()).keys.filter((k) => (k.icon || k.show) && !k.plugin && !k.image && !k.app_icon);
  const some = [...own.filter((k) => k.icon && k.color), ...own.filter((k) => liveOf(k.show)), ...own.filter((k) => k.icon && !k.color)];
  const three = [...new Set([some.find((k) => k.icon), some.find((k) => k.show), ...some].filter(Boolean))].slice(0, 3);
  const stand = [{ label: 'Play', icon: 'play', color: '#1E88E5' }, { show: 'cpu' }, { label: 'Mic', icon: 'mic', color: '#C62828' }];
  while (three.length < 3) three.push(stand[three.length]);
  const others = S.doc.profiles.filter((p) => (partOf(p, 'keypad')?.style || 'classic') !== now);
  return section('Key style',
    oneStop(h('div', { class: 'styles', role: 'radiogroup', 'aria-label': 'Key style' }, STYLES.map(([v, name, what]) => h('button', {
      class: `style-tile${v === now ? ' on' : ''}`, role: 'radio', 'aria-checked': String(v === now), title: what,
      onclick: () => { if (v !== now) commit(() => putStyle(P(), v), { panel: true }); renderLibrary(); },
    }, h('span', { class: 'mini-keys', 'aria-hidden': 'true' }, three.map((k) => miniKey(k, { ...pad, style: v }))), h('b', null, name))))),
    hint(STYLES.find(([v]) => v === now)?.[2] || ''),
    others.length ? h('div', { class: 'row', style: { marginTop: '10px' } }, h('button', {
      class: 'btn small',
      onclick: () => {
        // Those built on another take it from there.
        commit((d) => { for (const p of [...d.profiles].sort((a, b) => chainOf(a).length - chainOf(b).length)) putStyle(p, now); }, { panel: true });
        toast('Every profile’s keys have this style now. Undo (Ctrl+Z) takes it back.');
      },
    }, 'Use in every profile')) : null);
}

function keypadPanel() {
  const pad = partOf(P(), 'keypad') || {};
  const edit = (fn, structural = true, tag = null) => commit(() => { const p = P(); p.keypad ||= {}; fn(p.keypad); }, { panel: structural, tag });
  return [
    panelHead('Keypad', `15 keys on one screen · profile “${P().name}”`),
    baseNote(),
    styleSection(pad),
    section('Screen',
      levelField({ label: 'Brightness', value: pad.backlight, def: 'unchanged', tag: 'pad:bl', set: (v, s, t) => edit((o) => setOrDel(o, 'backlight', v), s, t) }),
      imageField({ label: 'Background picture', value: pad.screen, set: (v) => edit((o) => setOrDel(o, 'screen', v)) }),
      hint('Shows around and between the keys.')),
    section('Key scene',
      imageField({ label: 'Picture across the keys', value: pad.scene, set: (v) => edit((o) => setOrDel(o, 'scene', v)) }),
      hint('One picture spread over all 15 keys, behind their icons and labels; an animated GIF plays. Keys with a picture or color of their own keep it. A moving scene keeps the hub busier.')),
    section('Key defaults',
      colorField({ label: 'Key background', value: pad.key_color, inherit: '#000000', tag: 'pad:kc', set: (v, s, t) => edit((o) => setOrDel(o, 'key_color', v), s, t) }),
      colorField({ label: 'Key text', value: pad.text_color, inherit: '#FFFFFF', tag: 'pad:tc', set: (v, s, t) => edit((o) => setOrDel(o, 'text_color', v), s, t) }),
      hint('For keys that set no color of their own.')),
  ];
}

/** The number of row `j` of a list whose order can be changed, which drags the row. */
function stepGrip(j, count) {
  if (count < 2) return h('div', { class: 'step-n' }, `${j + 1}`);
  return h('div', {
    class: 'step-n grip', draggable: 'true', title: 'Drag to move',
    ondragstart: (e) => {
      const row = e.currentTarget.closest('.step-row');
      e.stopPropagation();
      S.dragRow = { j, list: row.parentElement };
      e.dataTransfer.effectAllowed = 'move';
      // Not as text: a box it's let go over would take that.
      e.dataTransfer.setData('application/x-misterhub-row', `${j + 1}`);
      e.dataTransfer.setDragImage(row, 10, 10);
      row.classList.add('dragged');
    },
    ondragend: (e) => { S.dragRow = null; e.currentTarget.closest('.step-row')?.classList.remove('dragged'); },
  }, `${j + 1}`, icon('grip'));
}

/** What makes row `j` take another of its list dropped on it: `move(from, by)` puts that one here. */
function dropRow(j, move) {
  const from = (e) => (S.dragRow && S.dragRow.list === e.currentTarget.parentElement && S.dragRow.j !== j ? S.dragRow.j : null);
  return {
    ondragover: (e) => {
      const f = from(e);
      if (f === null) return;
      e.preventDefault();
      e.stopPropagation();
      e.dataTransfer.dropEffect = 'move';
      e.currentTarget.classList.add(f < j ? 'drop-after' : 'drop-before');
    },
    ondragleave: (e) => { if (!e.currentTarget.contains(e.relatedTarget)) e.currentTarget.classList.remove('drop-after', 'drop-before'); },
    ondrop: (e) => {
      const f = from(e);
      if (f === null) return;
      e.preventDefault();
      e.stopPropagation();
      S.dragRow = null;
      move(f, j - f);
    },
  };
}

/** The lines of the dial's menu, each with its title, icon and action, in order. */
function menuEditor(menu, set) {
  const lines = () => clone(partOf(P(), 'dial')?.menu || []);
  const change = (j, fn, structural, tag) => { const l = lines(); fn(l[j]); set(l, structural, tag); };
  const move = (j, by) => { const l = lines(); const [x] = l.splice(j, 1); l.splice(j + by, 0, x); set(l, true); };
  return h('div', { class: 'steps' },
    menu.map((m, j) => h('div', { class: 'step-row', ...dropRow(j, move) },
      stepGrip(j, menu.length),
      h('div', { class: 'grow' },
        h('div', { class: 'row menu-line' },
          h('button', {
            class: 'icon-btn', title: 'Icon', 'aria-label': `Icon of line ${j + 1}`,
            onclick: async () => { const v = await pickIcon(m.icon, false); if (v) change(j, (x) => { x.icon = v; }, true); },
          }, m.icon ? iconEl(m.icon) || icon('image') : icon('image')),
          h('input', {
            type: 'text', class: 'grow', value: m.label || '', placeholder: 'What the screen says', 'aria-label': `Title of line ${j + 1}`,
            oninput: (e) => change(j, (x) => setOrDel(x, 'label', e.target.value || undefined), false, `dial:menu:${j}:label`),
          }),
          m.icon ? h('button', { class: 'icon-btn', title: 'No icon', 'aria-label': `No icon for line ${j + 1}`, onclick: () => change(j, (x) => { delete x.icon; }, true) }, icon('eyeOff')) : null),
        actionEditor({
          caption: null, tag: `dial:menu:${j}`,
          get: () => partOf(P(), 'dial')?.menu?.[j]?.action,
          set: (a, structural, tag) => change(j, (x) => setOrDel(x, 'action', a), structural, tag),
        })),
      h('div', { class: 'step-tools' },
        h('button', { class: 'icon-btn', title: 'Move up', 'aria-label': `Move line ${j + 1} up`, disabled: j === 0, onclick: () => move(j, -1) }, icon('up')),
        h('button', { class: 'icon-btn', title: 'Move down', 'aria-label': `Move line ${j + 1} down`, disabled: j === menu.length - 1, onclick: () => move(j, 1) }, icon('chevron')),
        h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': `Remove line ${j + 1}`, disabled: menu.length === 1, onclick: () => { const l = lines(); l.splice(j, 1); set(l, true); } }, icon('x'))))),
    h('div', { class: 'row' },
      h('button', { class: 'btn small', disabled: menu.length >= MENU_MAX, onclick: () => set([...lines(), { label: `Line ${menu.length + 1}`, action: { keys: '' } }], true) }, 'Add a line')),
    hint('Turn the dial to choose a line, and press it to run it. An action clicked in the list, or dragged onto the dial, becomes a new line.'));
}
/** How many more jobs a knob or the dial can have, besides its first. */
const JOBS_MAX = 8;
/** What a new job does: the first of these that isn't there yet. */
const NEW_JOBS = [
  { turn: { scroll: 1 } },
  { label: 'Zoom', turn: { clockwise: { keys: 'ctrl+=' }, anticlockwise: { keys: 'ctrl+-' } } },
  { label: 'Undo / redo', turn: { clockwise: { keys: 'ctrl+y' }, anticlockwise: { keys: 'ctrl+z' } } },
  { turn: { volume: 2 } },
  { turn: { app_volume: 2 } },
];
/**
 * What else a knob or the dial turns: a press goes on to the next. `obj` is the control as it's
 * seen, `ensure` the profile's own; `extra(job, change)` is what each job has besides its turn.
 */
function jobsSection({ id, obj, ensure, extra }) {
  const jobs = obj()?.jobs || [];
  const own = () => { const o = ensure(); o.jobs = o.jobs?.length ? o.jobs : clone(obj()?.jobs || []); return o.jobs; };
  const change = (fn, panel = true, tag = null) => commit(() => fn(own()), { panel, tag });
  const move = (j, by) => change((l) => { const [x] = l.splice(j, 1); l.splice(j + by, 0, x); });
  const add = () => {
    const there = [obj()?.turn, ...jobs.map((x) => x.turn)];
    change((l) => l.push(clone(NEW_JOBS.find((n) => !there.some((t) => sameJson(t, n.turn))) || NEW_JOBS[0])));
  };
  return section('More jobs',
    jobs.length ? h('div', { class: 'steps jobs' }, jobs.map((job, j) => h('div', { class: 'step-row', ...dropRow(j, move) },
      stepGrip(j, jobs.length),
      h('div', { class: 'grow' },
        nameField(() => obj()?.jobs?.[j], () => own()[j], `${id}:job:${j}:label`),
        turnEditor({ id: `${id}:job:${j}`, obj: () => obj()?.jobs?.[j], ensure: () => own()[j], labels: ['Clockwise', 'Counterclockwise'], brief: true }),
        extra(job, (fn, panel = true, tag = null) => change((l) => fn(l[j]), panel, tag), `${id}:job:${j}`)),
      h('div', { class: 'step-tools' },
        h('button', { class: 'icon-btn', title: 'Move up', 'aria-label': `Move job ${j + 1} up`, disabled: j === 0, onclick: () => move(j, -1) }, icon('up')),
        h('button', { class: 'icon-btn', title: 'Move down', 'aria-label': `Move job ${j + 1} down`, disabled: j === jobs.length - 1, onclick: () => move(j, 1) }, icon('chevron')),
        h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': `Remove job ${j + 1}`, onclick: () => change((l) => l.splice(j, 1)) }, icon('x')))))) : null,
    hint('Let one knob adjust several things: press it for the next, turn it to adjust.'),
    h('div', { class: 'row' }, h('button', { class: 'btn small', disabled: jobs.length >= JOBS_MAX, onclick: add }, 'Add a job')));
}
/** What a press does where there are more jobs. */
const nextJob = () => section('Press', hint('A press goes on to the next job, and after the last to the first again.'));

/** What a new menu starts with. */
const newMenu = () => [
  { label: 'Play / pause', icon: 'play', action: { media: 'play_pause' } },
  { label: 'Next track', icon: 'next', action: { media: 'next' } },
  { label: 'Mute', icon: 'mute', action: { media: 'mute' } },
];

function dialPanel() {
  const dial = partOf(P(), 'dial') || {};
  const menu = !dial.plugin && dial.menu?.length ? dial.menu : null;
  const edit = (fn, structural = true, tag = null) => commit(() => { const p = P(); p.dial ||= {}; fn(p.dial); }, { panel: structural, tag });
  const screenKind = !dial.screen ? 'own' : (liveOf(dial.screen) ? 'live' : 'image');
  const plugin = section('Plugin', pluginChooser({
    obj: () => partOf(P(), 'dial'), ensure: () => { const p = P(); p.dial ||= {}; return p.dial; }, forKeys: false,
    clear: (x) => { delete x.turn; delete x.press; delete x.hold; delete x.double; delete x.screen; delete x.menu; delete x.jobs; },
  }), dial.plugin ? hint('The plugin gets the turns and presses, and draws the screen.') : null);
  return [
    panelHead('Dial', `Round screen, turn and press · profile “${P().name}”`),
    baseNote(),
    dial.plugin ? plugin : null,
    dial.plugin ? null : section('What it does',
      seg([['own', 'A turn and a press'], ['menu', 'A menu']], menu ? 'menu' : 'own', (v) => {
        if ((v === 'menu') === !!menu) return;
        edit((o) => { o.menu = v === 'menu' ? newMenu() : []; });
      }),
      menu ? [h('div', { style: { height: '10px' } }), menuEditor(menu, (l, structural = true, tag = null) => edit((o) => { o.menu = l; }, structural, tag))] : null),
    dial.plugin || menu ? null : section('Turn', nameField(() => partOf(P(), 'dial'), () => { const p = P(); p.dial ||= {}; return p.dial; }, 'dial:label'), turnEditor({
      id: 'dial', obj: () => partOf(P(), 'dial'), ensure: () => { const p = P(); p.dial ||= {}; return p.dial; },
      labels: ['Clockwise', 'Counterclockwise'], pressMute: true,
    })),
    dial.plugin || menu ? null : jobsSection({
      id: 'dial', obj: () => partOf(P(), 'dial'), ensure: () => { const p = P(); p.dial ||= {}; return p.dial; },
      extra: (job, change) => field('The screen shows', dropdown('The screen shows', [['', 'The dial’s usual reading'], ...LIVE.filter(([v]) => v !== 'claude' && !KEYS_ONLY.includes(v))],
        typeof job.screen === 'string' ? job.screen : '', (v) => change((o) => setOrDel(o, 'screen', v || undefined)))),
    }),
    dial.plugin || menu ? null : dial.jobs?.length ? nextJob() : section('Press', pressEditor({
      tag: 'dial:press', get: () => partOf(P(), 'dial'), set: (a, s, t) => edit((o) => setOrDel(o, 'press', a), s, t),
    })),
    section('Screen',
      dial.plugin || menu ? null : field('Shows', seg([['own', 'Its own picture'], ['live', 'Live reading'], ['image', 'A picture']], screenKind, async (k) => {
        if (k === 'image') {
          const picked = await MH.call('pickImage');
          if (picked) edit((o) => { o.screen = picked; });
        } else edit((o) => setOrDel(o, 'screen', k === 'live' ? 'volume' : undefined));
      })),
      screenKind === 'live' && !dial.plugin && !menu ? liveField(liveOf(dial.screen)[0], (v) => edit((o) => { o.screen = v; if (v !== 'clock') delete o.zone; }),
        dial.zone, (z) => edit((o) => setOrDel(o, 'zone', z)), true) : null,
      screenKind === 'image' && !dial.plugin && !menu ? imageField({ label: 'Picture', value: dial.screen, set: (v) => edit((o) => setOrDel(o, 'screen', v)) }) : null,
      levelField({ label: 'Brightness', value: dial.backlight, def: 'unchanged', tag: 'dial:bl', set: (v, s, t) => edit((o) => setOrDel(o, 'backlight', v), s, t) })),
    moreOptions([
      dial.plugin ? null : section('Hold and press twice', holdEditors({ id: 'dial', get: () => partOf(P(), 'dial'), set: (f, a, s, t) => edit((o) => setOrDel(o, f, a), s, t) })),
      dial.plugin ? null : plugin,
    ]),
  ];
}

function knobPanel(pos) {
  const ensure = () => { const p = P(); p.knobs ||= {}; p.knobs[pos] ||= {}; return p.knobs[pos]; };
  const knob = partOf(P(), 'knobs')?.[pos] || {};
  const edit = (fn, structural = true, tag = null) => commit(() => fn(ensure()), { panel: structural, tag });
  const l = lightFor(P(), 'knobs');
  const plugin = section('Plugin', pluginChooser({
    obj: () => partOf(P(), 'knobs')?.[pos], ensure, forKeys: false,
    clear: (x) => { delete x.turn; delete x.press; delete x.hold; delete x.double; delete x.jobs; },
  }), knob.plugin ? hint('The plugin gets the turns and presses. Knobs have no screen, so it can’t show anything here.') : null);
  return [
    panelHead(KNOBS[pos], `Knob module · profile “${P().name}”`),
    baseNote(),
    knob.plugin ? plugin : null,
    knob.plugin ? null : section('Turn', nameField(() => partOf(P(), 'knobs')?.[pos], ensure, `knob:${pos}:label`), turnEditor({ id: `knob:${pos}`, obj: () => partOf(P(), 'knobs')?.[pos], ensure, labels: ['Clockwise', 'Counterclockwise'], pressMute: true })),
    knob.plugin ? null : jobsSection({
      id: `knob:${pos}`, obj: () => partOf(P(), 'knobs')?.[pos], ensure,
      extra: (job, change, tag) => colorField({
        label: 'The knob’s color meanwhile', value: job.color, inherit: knob.color || l.color || null, tag: `${tag}:color`,
        set: (v, s, t) => change((o) => setOrDel(o, 'color', v), s, t),
      }),
    }),
    knob.plugin ? null : knob.jobs?.length ? nextJob() : section('Press', pressEditor({
      tag: `knob:${pos}:press`, get: () => partOf(P(), 'knobs')?.[pos], set: (a, s, t) => edit((o) => setOrDel(o, 'press', a), s, t),
    })),
    section('Lighting',
      colorField({
        label: 'This knob’s color', value: knob.color, inherit: l.color || null, tag: `knob:${pos}:color`,
        set: (v, s, t) => edit((o) => setOrDel(o, 'color', v), s, t),
      }),
      hint('Over the knob lighting color. Effect and brightness are under lighting.'),
      h('button', { class: 'btn small', style: { marginTop: '10px' }, onclick: () => select({ t: 'lighting', m: 'knobs' }) }, icon('light'), ' Knob lighting')),
    moreOptions([
      knob.plugin ? null : section('Hold and press twice', holdEditors({ id: `knob:${pos}`, get: () => partOf(P(), 'knobs')?.[pos], set: (f, a, s, t) => edit((o) => setOrDel(o, f, a), s, t) })),
      knob.plugin ? null : plugin,
    ]),
  ];
}

function wheelPanel(side) {
  const ensure = () => { const p = P(); p.wheels ||= {}; p.wheels[side] ||= {}; return p.wheels[side]; };
  return [
    panelHead(WHEELS[side], `Scroll wheel module · profile “${P().name}”`),
    baseNote(),
    section('Roll', nameField(() => partOf(P(), 'wheels')?.[side], ensure, `wheel:${side}:label`), turnEditor({ id: `wheel:${side}`, obj: () => partOf(P(), 'wheels')?.[side], ensure, labels: ['Roll down (towards you)', 'Roll up (away from you)'] })),
  ];
}

function faderPanel(n) {
  const ensure = () => { const p = P(); p.faders ||= {}; p.faders[n] ||= {}; return p.faders[n]; };
  const get = () => partOf(P(), 'faders')?.[n];
  const f = get() || {};
  const edit = (fn, structural = true, tag = null) => commit(() => fn(ensure()), { panel: structural, tag });
  const setSets = (v, structural = true, tag = null) => edit((o) => setOrDel(o, 'sets', v), structural, tag);
  const s = f.sets;
  const kind = faderKind(s);
  const kids = [field(null, h('select', {
    'aria-label': 'What this fader sets',
    onchange: (e) => {
      const k = e.target.value;
      setSets(!k ? undefined : k === 'app_volume' ? { app_volume: '' } : k === 'midi' ? { midi: { cc: 7 } }
        : k === 'obs' ? { obs: '' } : k === 'streamlabs' ? { streamlabs: '' } : k === 'light' ? { light: '' } : k);
    },
  }, FADER_SETS.map(([v, label]) => h('option', { value: v, selected: v === kind }, label))))];
  const tag = `fader:${n}:sets`;
  if (kind === 'volume') {
    kids.push(hint('Sets the master volume: the bottom is silent, the top is full. Moving it up also unmutes.'));
  } else if (kind === 'app_in_front') {
    kids.push(hint('Sets the volume of whichever app is in front, as in Windows’ volume mixer.'));
  } else if (kind === 'app_volume') {
    kids.push(field(null, h('input', {
      type: 'text', value: appsText(s.app_volume), placeholder: 'spotify, vlc', spellcheck: 'false', list: 'fader-apps', 'aria-label': 'App',
      oninput: (e) => setSets({ app_volume: appsOf(e.target.value) }, false, tag),
    }), h('datalist', { id: 'fader-apps' }, (S.openApps || []).map((w) => h('option', { value: w.exe }, w.title)))),
    hint('Sets their volume, as in Windows’ volume mixer, even while another app is in front. Name a program (spotify), or several with commas between (spotify, vlc).'));
    if (!S.openApps) {
      S.openApps = [];
      MH.call('windows').then((list) => { S.openApps = list || []; if (S.sel.t === 'fader') renderPanel(); }).catch(() => {});
    }
  } else if (kind === 'mic') {
    kids.push(hint('Sets the default microphone’s level.'));
  } else if (kind === 'brightness') {
    kids.push(field(null, h('select', {
      'aria-label': 'Which monitor', onchange: (e) => setSets(Number(e.target.value) ? { monitor: Number(e.target.value) } : 'brightness'),
    }, [[0, 'Every monitor'], [1, 'Monitor 1'], [2, 'Monitor 2'], [3, 'Monitor 3'], [4, 'Monitor 4']]
      .concat(s.monitor > 4 ? [[s.monitor, `Monitor ${s.monitor}`]] : [])
      .map(([v, label]) => h('option', { value: v, selected: v === (s.monitor || 0) }, label)))),
    hint('Sets the monitor’s own brightness, the one its buttons set. Most desktop monitors allow it (DDC/CI); laptop screens usually don’t. Monitors are counted in the order Windows lists them.'));
  } else if (kind === 'hub_brightness') {
    kids.push(hint('Sets how bright the keypad and dial screens are, over what the profile sets, until MisterHUB stops.'));
  } else if (kind === 'midi') {
    const m = s.midi || {};
    const store = (patch, structural = false) => {
      const next = { ...get()?.sets?.midi, ...patch };
      for (const k of Object.keys(next)) if (next[k] === undefined || next[k] === '') delete next[k];
      setSets({ midi: next }, structural, tag);
    };
    const num = (label, key, min, max, placeholder) => field(label, h('input', {
      type: 'number', min, max, value: m[key] ?? '', placeholder, 'aria-label': label,
      onchange: (e) => {
        const raw = e.target.value.trim();
        const v = Math.round(Number(raw));
        if (Number.isNaN(v) || v < min || v > max || (!raw && key === 'cc')) { toast(`Use ${min} to ${max}.`); e.target.value = get()?.sets?.midi?.[key] ?? ''; return; }
        store({ [key]: raw ? v : undefined });
      },
    }));
    loadMidiOutputs();
    kids.push(field('Output', h('select', {
      'aria-label': 'MIDI output', onchange: (e) => store({ device: e.target.value || undefined }, true),
    }, [h('option', { value: '', selected: !m.device }, 'The first one'), ...(S.midiOutputs || [])
      .concat(m.device && !(S.midiOutputs || []).includes(m.device) ? [m.device] : [])
      .map((o) => h('option', { value: o, selected: o === m.device }, o))])),
    h('div', { class: 'row' }, h('div', { class: 'grow' }, num('Controller', 'cc', 0, 127, '7')), h('div', { class: 'grow' }, num('Channel', 'channel', 1, 16, '1'))),
    hint('Sends the controller from 0 at the bottom to 127 at the top. To reach a music app, send to a virtual port such as loopMIDI and pick that port in the app.'));
  } else if (kind === 'obs') {
    kids.push(field(null, h('input', {
      type: 'text', value: s.obs || '', list: 'obs-inputs', placeholder: 'Mic/Aux', spellcheck: 'false', 'aria-label': 'Source',
      oninput: (e) => setSets({ obs: e.target.value }, false, tag),
    }), h('datalist', { id: 'obs-inputs' }, (S.obsLists?.inputs || []).map((x) => h('option', { value: x })))),
    hint(S.doc.obs ? 'Sets the source’s volume in OBS’s audio mixer.' : 'Turn OBS on under Settings › Connections first.', !S.doc.obs));
    loadObsLists();
  } else if (kind === 'streamlabs') {
    kids.push(field(null, h('input', {
      type: 'text', value: s.streamlabs || '', list: 'sl-sounds', placeholder: 'Mic/Aux', spellcheck: 'false', 'aria-label': 'Source',
      oninput: (e) => setSets({ streamlabs: e.target.value }, false, tag),
    }), h('datalist', { id: 'sl-sounds' }, (S.slLists?.sounds || []).map((x) => h('option', { value: x })))),
    needsOn('streamlabs') || hint('Moves the source’s slider in Streamlabs Desktop’s mixer.'));
    loadSlLists();
  } else if (kind === 'light') {
    kids.push(field(null, h('input', {
      type: 'text', class: 'mono', value: s.light || '', list: 'ha-lights', placeholder: 'light.desk', spellcheck: 'false', 'aria-label': 'Home Assistant light',
      oninput: (e) => setSets({ light: e.target.value.trim() }, false, tag),
    }), h('datalist', { id: 'ha-lights' }, (S.haEntities || []).filter((x) => x.id.startsWith('light.')).map((x) => h('option', { value: x.id }, raw(x.name))))),
    hint(S.doc.home_assistant ? 'Sets the light’s brightness; the bottom turns it off.' : 'Set up Home Assistant under Settings › Connections first.', !S.doc.home_assistant));
    loadHaEntities();
  }
  const at = S.faderAt?.[n - 1];
  const l = lightFor(P(), 'sliders');
  return [
    panelHead(faderTitle(n), `Fader module · profile “${P().name}”`),
    baseNote(),
    section('Sets', nameField(get, ensure, `fader:${n}:label`), kids,
      kind ? hint('Sent only when you move the fader, so nothing jumps when MisterHUB starts or the profile changes.') : null,
      h('div', { class: 'hint', id: 'fader-now' }, at === undefined ? 'Move the fader to see where it stands.' : `Now at ${at} %`)),
    section('Lighting',
      colorField({
        label: 'This fader’s color', value: f.color, inherit: l.color || null, tag: `fader:${n}:color`,
        set: (v, st, t) => edit((o) => setOrDel(o, 'color', v), st, t),
      }),
      hint('Over the fader lighting color. Effect and brightness are under lighting.'),
      h('button', { class: 'btn small', style: { marginTop: '10px' }, onclick: () => select({ t: 'lighting', m: 'sliders' }) }, icon('light'), ' Fader lighting')),
  ];
}

function lightingPanel() {
  const scope = S.lightScope;
  const m = S.lightModule;
  const holder = (d) => (scope === 'all' ? d : d.profiles[S.p]);
  const target = (create) => {
    const o = holder(S.doc);
    if (create) o.lighting ||= {};
    let t = o.lighting;
    if (t && m !== 'all') {
      if (create) t[m] ||= {};
      t = t[m];
    }
    return t;
  };
  const here = target(false) || {};
  const edit = (fn, structural = true, tag = null) => commit(() => {
    fn(target(true));
    // Tidy empty sections so the file stays clean.
    const o = holder(S.doc);
    if (o.lighting) {
      for (const k of ['base', 'knobs', 'sliders']) if (o.lighting[k] && !Object.keys(o.lighting[k]).length) delete o.lighting[k];
      if (!Object.keys(o.lighting).length) delete o.lighting;
    }
  }, { panel: structural, tag });

  // What applies at this spot if the fields here are left unset.
  const p = P();
  const mods = m === 'all' ? ['base', 'knobs', 'sliders'] : [m];
  const below = (mod) => {
    if (scope === 'all') return m === 'all' ? {} : { effect: S.doc.lighting?.effect, color: S.doc.lighting?.color, brightness: S.doc.lighting?.brightness };
    const a = m === 'all' ? {} : { effect: p.lighting?.effect, color: p.lighting?.color, brightness: p.lighting?.brightness };
    // Then the profile it's built on, then every profile's.
    const bl = baseOf(p) ? partOf(baseOf(p), 'lighting') : undefined;
    const f = m === 'all' ? { effect: bl?.effect, color: bl?.color, brightness: bl?.brightness } : lightAt(bl, mod);
    const b = lightAt(S.doc.lighting, mod);
    return { effect: a.effect ?? f.effect ?? b.effect, color: a.color ?? f.color ?? b.color, brightness: a.brightness ?? f.brightness ?? b.brightness };
  };
  const inherited = below(mods[0]);
  const effEffect = here.effect ?? inherited.effect ?? ((here.color ?? inherited.color) ? 'static' : null);

  const effects = h('div', { class: 'effects', style: { '--L': here.color ?? inherited.color ?? '#A855F7' } },
    h('button', {
      class: here.effect === undefined ? 'on' : '', 'aria-pressed': String(here.effect === undefined), title: 'Leave it to the level below',
      onclick: () => edit((o) => delete o.effect),
    }, effectPicture('default'), 'Default'),
    EFFECTS.map(([v, label]) => h('button', {
      class: `${here.effect === v ? 'on' : ''}${here.effect === undefined && effEffect === v ? ' inherit' : ''}`,
      'aria-pressed': String(here.effect === v), onclick: () => edit((o) => { o.effect = v; }),
    }, effectPicture(v), label)));

  const shown = mods.filter((mod) => mods.length === 1 || mod === 'base' || present(mod) || S.doc.lighting?.[mod]);
  const summary = shown.map((mod) => {
    const l = lightFor(p, mod);
    const eff = l.effect ?? (l.color ? 'static' : null);
    const text = eff
      ? `${tr(EFFECTS.find((e) => e[0] === eff)[1])}${COLOR_EFFECTS.includes(eff) && l.color ? ` ${l.color}` : ''}, brightness ${l.brightness ?? 100}`
      : (l.brightness !== undefined ? `its own effect, brightness ${l.brightness}` : 'its own effect (rainbow out of the box)');
    return h('div', null, h('span', { class: 'led-dot' }, lit(ledLook(l, null), 'round')), h('b', null, LED_MODULES.find(([v]) => v === mod)[1]), ': ', text);
  });

  const any = !!S.doc.lighting || S.doc.profiles.some((pp) => pp.lighting);
  // Looking at every profile's lighting while this one sets its own: say what wins.
  const own = (q) => { const l = q?.lighting; return !!l && ['effect', 'color', 'brightness', 'base', 'knobs', 'sliders'].some((k) => l[k] !== undefined); };
  const holderOf = own(p) ? p : baseOf(p) && own(baseOf(p)) ? baseOf(p) : null;
  const overridden = scope === 'all' && holderOf;
  const master = seg(LIGHT_SWITCH, S.lights || 'on', (v) => {
    S.lights = v;
    MH.call('setLights', { mode: v }).catch((e) => toast(`Couldn’t set the lights: ${e.message || e}`));
    renderStage(); renderPanel();
  });
  master.setAttribute('aria-label', tr('Lights'));
  master.title = tr('A switch over every profile: Dim or Off never changes a profile’s colors or effects. The tray menu and a key (Lights, in the list) can flip it too.');
  const bright = section('Brightness',
    levelField({
      label: null, value: here.brightness, def: inherited.brightness ?? 100, tag: `light:${scope}:${m}:bright`,
      set: (v, s, t) => edit((o) => setOrDel(o, 'brightness', v), s, t),
    }));
  bright.classList.add('bright');
  bright.style.setProperty('--L', here.color ?? inherited.color ?? '#FFFFFF');
  return h('div', { class: 'light-page' },
    h('div', { class: 'light-stage' }, STAGE,
      h('div', { class: 'light-now' }, h('div', { class: 'light-title' }, `In “${p.name}” the LEDs show`), summary)),
    h('div', { class: 'light-side' },
    h('div', { class: 'light-head' }, h('h2', { class: 'p-title' }, 'Lighting'), master),
    S.lights === 'off' || S.lights === 'dim' ? hint(S.lights === 'off'
      ? 'Off for every profile, status lights too. Profiles keep their lighting for when you turn the lights back on.'
      : 'Every profile’s lighting at a quarter of its brightness. Profiles keep their own settings.') : null,
    section('Applies to',
      h('div', { class: 'light-to' },
        seg([['all', 'Every profile'], ['profile', `Only “${p.name}”`]], scope, (v) => { S.lightScope = v; renderPanel(); }),
        seg(LED_MODULES.map(([v, label]) => [v, v === 'all' ? 'All' : label]), m, (v) => { S.lightModule = v; S.sel = { t: 'lighting', m: v === 'all' ? undefined : v }; renderStage(); renderPanel(); })),
      hint(scope === 'all'
        ? (m === 'all' ? 'Shared by every LED module in every profile.' : `Only the ${m}, in every profile.`)
        : `Only while “${p.name}” is active; overrides the every-profile settings.${p.base ? ` What’s left at Default comes from “${p.base}”.` : ''}`),
      overridden ? h('div', { class: 'notice' },
        holderOf === p
          ? `“${p.name}” has lighting of its own, which wins over these while it’s on: change it under Only “${p.name}”.`
          : `“${p.name}” takes its lighting from “${holderOf.name}”, which wins over these while it’s on.`,
        h('div', { class: 'row' }, h('button', {
          class: 'btn small',
          onclick: () => {
            const name = holderOf.name;
            commit((d) => { delete d.profiles.find((q) => q.name === name).lighting; }, { panel: true });
            toast(`“${name}” uses every profile’s lighting now.`);
          },
        }, `Use these in “${holderOf.name}”${holderOf === p ? '' : ' and the profiles built on it'}`))) : null),
    section('Effect', effects),
    section('Color',
      colorField({
        label: null, value: here.color, inherit: inherited.color || null, tag: `light:${scope}:${m}:color`,
        set: (v, s, t) => edit((o) => setOrDel(o, 'color', v), s, t),
      }),
      effEffect && !COLOR_EFFECTS.includes(effEffect) ? hint(`${EFFECTS.find((e) => e[0] === effEffect)[1]} makes its own colors; the color shows with static, breathing, strobe and spring.`) : null),
    bright,
    h('div', { class: 'row light-foot' },
      Object.keys(here).filter((k) => !['base', 'knobs', 'sliders'].includes(k)).length
        ? h('button', { class: 'btn small', onclick: () => edit((o) => { delete o.effect; delete o.color; delete o.brightness; }) }, 'Clear these settings') : null,
      any ? h('button', {
        class: 'btn small danger', title: 'Remove every lighting setting so the modules run their own effect',
        onclick: () => commit((d) => { delete d.lighting; for (const pp of d.profiles) delete pp.lighting; }, { panel: true }),
      }, 'Use the modules’ own effect') : null),
    statusSection()));
}

/** A small picture of an effect, which moves while it's pointed at or picked (app.css). */
function effectPicture(v) {
  const bar = (x, w, c, o = 1, y = 22, cls = '') => `<rect x="${x}" y="${y}" width="${w}" height="6" rx="3" fill="${c}" opacity="${o}"${cls && ` class="${cls}"`}/>`;
  const own = 'var(--L)';
  const many = ['#ff3b5c', '#ff9a3b', '#f5e13b', '#3bf58a', '#3bb6ff', '#a43bff'];
  const blend = (id) => `<linearGradient id="${id}">${[...many, many[0]].map((c, i) => `<stop offset="${i / 6}" stop-color="${c}"/>`).join('')}</linearGradient>`;
  const draw = {
    default: () => '<rect x="10.5" y="22" width="79" height="6" rx="3" fill="none" stroke="#8e8e99" stroke-width="1.5" stroke-dasharray="4 3"/>',
    off: () => bar(10, 80, '#3a3a42'),
    static: () => bar(10, 80, own),
    breathing: () => bar(10, 80, own, 0.2, 12) + bar(10, 80, own, 0.5) + bar(10, 80, own, 1, 32, 'mv breathe'),
    strobe: () => [0, 1, 2, 3, 4].map((i) => bar(10 + i * 16, 13.5, own, i % 2 ? 0.15 : 1, 22, 'mv flash')).join(''),
    spring: () => `${bar(10, 80, own, 0.25)}<g class="mv sway">${bar(34, 34, own)}${bar(43, 16, '#fff', 0.85)}</g>`,
    cycling: () => `<g class="mv hue">${bar(10, 80, many[0], 1, 10)}${bar(10, 80, many[3])}${bar(10, 80, many[4], 1, 34)}</g>`,
    random: () => `<g class="mv hop">${[4, 1, 5, 3, 0, 2].map((c, i) => bar(10 + i * 13.4, 11, many[c])).join('')}</g>`,
    wave: () => `${blend('fx-wave')}<path class="mv hue" d="M8 25C18 8 28 8 37 25S56 42 65 25 83 8 92 25" fill="none" stroke="url(#fx-wave)" stroke-width="5" stroke-linecap="round"/>`,
    water: () => [[22, '#2563ff', 0.6], [15, '#22b8ff', 0.8], [8, '#7ff3ff', 1]].map(([r, c, o]) => `<ellipse class="mv ripple" cx="50" cy="25" rx="${r * 1.6}" ry="${r * 0.7}" fill="none" stroke="${c}" stroke-width="3.5" opacity="${o}"/>`).join(''),
    rainbow: () => `${blend('fx-bow')}${bar(10, 80, 'url(#fx-bow)', 1, 22, 'mv hue')}`,
  };
  const t = document.createElement('template');
  t.innerHTML = `<svg viewBox="0 0 100 50" aria-hidden="true">${draw[v]()}</svg>`;
  return t.content.firstChild;
}

function profilePanel() {
  const p = P();
  const isStart = startProfileName() === p.name;
  const name = h('input', {
    id: 'profile-name', type: 'text', value: p.name, 'aria-label': 'Profile name',
    onchange: (e) => {
      const v = e.target.value.trim();
      const problem = nameProblem(v, S.p);
      if (problem) { e.target.value = p.name; toast(problem); return; }
      renameProfile(p.name, v);
    },
  });
  const v = view(p);
  const bound = v.keys.filter((k) => k.action || k.show || k.plugin).length;
  const fromBase = v.keys.filter((k) => keyHas(k) && inheritedFrom(k)).length;
  const bases = basesFor(p);
  const used = S.doc.profiles.filter((q) => q.base === p.name);
  return [
    panelHead(raw(p.name), 'Profile'),
    section('Profile', field('Name', name),
      iconField({
        label: 'Icon', value: p.icon, apps: false,
        set: (v) => commit((d) => setOrDel(d.profiles[S.p], 'icon', v), { panel: true }),
      }),
      hint(profileApp(p)
        ? `Settings shows ${profileApp(p).name}’s own icon for this profile, as it’s installed here; this one where it isn’t.`
        : 'Shown beside the profile’s name. Where one of the apps it follows is installed, that app’s own icon shows instead.'),
      isStart
        ? hint('★ MisterHUB starts in this profile.')
        : h('button', { class: 'btn small', onclick: () => commit((d) => { d.profile = p.name; }, { panel: true }) }, 'Start MisterHUB in this profile')),
    S.doc.profiles.length > 1 ? section('Based on',
      field(null, h('select', {
        'aria-label': 'Based on',
        onchange: (e) => setBase(e.target.value || null),
      }, h('option', { value: '', selected: !p.base }, 'Nothing: it stands on its own'),
      bases.map((q) => h('option', { value: q.name, selected: q.name === p.base }, raw(q.name))))),
      hint(p.base
        ? `Keys, knobs, wheels, dial and lighting this profile leaves empty come from “${p.base}”, so a change there shows here too. ${fromBase} of its keys come from there.`
        : 'Build this profile on another to share keys: set the volume knob, mute and clock once in a profile such as “Base”, and every profile built on it has them.'),
      used.length ? hint(`Built on this one: ${used.map((q) => `“${q.name}”`).join(', ')}.`) : null) : null,
    appsSection(p),
    S.onHub === p.name && whyText() ? section('On the hub now',
      hint(whyText()),
      toggle('Stay on this profile', isPinned(), (on) => pinHub(on)),
      hint('While it stays, the hub doesn’t change profile by itself, whatever app is in front. The tray menu and a key can do this too.')) : null,
    S.doc.profiles.length > 1 ? section('Keys',
      field('Copy every key from', h('select', {
        'aria-label': 'Copy every key from',
        onchange: (e) => { const v = e.target.value; e.target.value = ''; if (v) copyKeysFrom(v); },
      }, h('option', { value: '' }, 'Pick a profile…'),
      S.doc.profiles.filter((q) => q !== p).map((q) => h('option', { value: q.name }, raw(q.name))))),
      hint('This profile’s keys and keypad colors are replaced. Right-click a key to copy just that one; drag a key onto another to swap them.')) : null,
    section('In this profile', h('div', { class: 'layers' },
      h('div', null, h('b', null, `${bound}`), ` of 15 keys do something`),
      h('div', null, h('b', null, 'Dial'), ': ', v.dial?.menu?.length ? 'a menu' : describeAction(v.dial?.press), v.dial?.turn && !v.dial?.menu?.length ? ' · turns' : ''),
      Object.keys(KNOBS).map((k) => h('div', null, h('b', null, KNOBS[k]), ': ', v.knobs?.[k]?.turn || v.knobs?.[k]?.press ? 'set' : 'nothing')),
      h('div', null, h('b', null, 'Lighting'), ': ', p.lighting ? 'its own' : v.lighting ? `from “${p.base}”` : 'shared'))),
    h('div', { class: 'row' },
      h('button', { class: 'btn small', onclick: () => duplicateProfile() }, 'Duplicate'),
      h('button', { class: 'btn small danger', disabled: S.doc.profiles.length < 2, onclick: () => deleteProfile() }, 'Delete profile')),
  ];
}

/** "obs64.EXE" -> "obs64", "Chrome: YouTube" -> "chrome: YouTube"; null if not a program name. */
function normalApp(text) {
  if (/^\s*[a-z]:[\\/]/i.test(text)) return null; // a path, not a program name
  const i = text.indexOf(':');
  let exe = (i < 0 ? text : text.slice(0, i)).trim().toLowerCase();
  const title = i < 0 ? '' : text.slice(i + 1).trim();
  if (exe.endsWith('.exe')) exe = exe.slice(0, -4);
  if (!exe || /[\\/]/.test(exe)) return null;
  return title ? `${exe}: ${title}` : exe;
}

const appKey = (rule) => normalApp(rule)?.toLowerCase();

/** Apps this profile takes over for, with suggestions from the windows open now. */
function appsSection(p) {
  const apps = p.apps || [];
  if (!S.openApps) {
    S.openApps = [];
    MH.call('windows').then((list) => { S.openApps = list || []; if (S.sel.t === 'profile') renderPanel(); }).catch(() => {});
  }
  const add = (text) => {
    const rule = normalApp(text);
    if (!rule) { toast('Give a program name, such as obs64 or chrome: YouTube.'); return false; }
    const owner = S.doc.profiles.find((q) => (q.apps || []).some((r) => appKey(r) === rule.toLowerCase()));
    if (owner) { toast(owner === p ? `“${rule}” is already here.` : `“${rule}” already follows the profile “${owner.name}”.`); return false; }
    commit((d) => { const q = d.profiles[S.p]; q.apps = [...(q.apps || []), rule]; }, { panel: true });
    return true;
  };
  const input = h('input', {
    type: 'text', list: 'open-apps', placeholder: 'obs64, or chrome: YouTube', 'aria-label': 'Add an app',
    onkeydown: (e) => { if (e.key === 'Enter' && e.target.value.trim()) { if (add(e.target.value)) e.target.value = ''; } },
  });
  const taken = new Set(S.doc.profiles.flatMap((q) => (q.apps || []).map(appKey)));
  return section('Follows these apps',
    apps.length ? h('div', { class: 'chips' }, apps.map((rule, i) => h('span', { class: 'chip' }, raw(rule),
      h('button', {
        class: 'chip-x', title: `Remove ${rule}`, 'aria-label': `Remove ${rule}`,
        onclick: () => commit((d) => {
          const q = d.profiles[S.p];
          q.apps.splice(i, 1);
          if (!q.apps.length) delete q.apps;
        }, { panel: true }),
      }, icon('x'))))) : null,
    h('div', { class: 'row' }, input,
      h('button', { class: 'btn small', onclick: () => { if (input.value.trim() && add(input.value)) input.value = ''; } }, 'Add')),
    h('datalist', { id: 'open-apps' }, S.openApps
      .filter((a) => !taken.has(a.exe))
      .map((a) => h('option', { value: a.exe }, a.title))),
    hint(apps.length
      ? 'While one of these is in front, this profile takes over; leaving it goes back to the profile you picked. Add “: words” to match only windows whose title has them.'
      : 'Add a program, and this profile takes over while it is in front. Suggestions come from the windows open now.'),
    apps.length ? field('During a call', seg([['follow', 'Follow the app in front'], ['stay', 'Stay on the hub']], P().stay_in_calls ? 'stay' : 'follow',
      (v) => commit((d) => setOrDel(d.profiles[S.p], 'stay_in_calls', v === 'stay' ? true : undefined), { panel: true }))) : null,
    apps.length && P().stay_in_calls ? hint('While one of these apps uses the microphone or camera, this profile stays on the hub whatever app you’re in, and comes back by itself when a call starts. Its keys can reach the call with “Shortcut in another app”.') : null);
}

/** The button that asks for a newer MisterHUB, and under it what came of it. */
function updateChecker() {
  const u = S.updateCheck;
  const found = S.update;
  const checking = u === 'checking';
  const check = h('button', { class: `btn small${found ? '' : ' primary'}`, disabled: checking, onclick: () => checkUpdate() },
    checking ? 'Checking…' : 'Check for updates');
  let status = null;
  if (found) status = hint(`MisterHUB ${found.version} is out. You have ${S.version}.`);
  else if (u?.error) status = hint(`Couldn’t check: ${u.error}`, true);
  else if (u && !checking) status = hint(`MisterHUB ${S.version} is the newest version.`);
  return [
    h('div', { class: 'row' },
      found && !S.portable ? h('button', { class: 'btn small primary', onclick: () => installUpdate() }, 'Update now') : null,
      found ? h('button', { class: `btn small${S.portable ? ' primary' : ''}`, onclick: () => MH.call('updatePage') }, S.portable ? 'Download' : 'What’s new') : null,
      check),
    h('div', { role: 'status', class: 'update-said' }, status),
    found && S.portable ? hint('This copy is portable: quit MisterHUB, then unpack the new zip over this folder. Your settings in its data folder stay.') : null,
  ];
}

/** About › Updates: checking now, and the daily check. */
function updatesSection() {
  return section('Updates', updateChecker(),
    toggle('Look for a newer MisterHUB once a day', S.doc.update_check !== false,
      (on) => commit((d) => setOrDel(d, 'update_check', on ? undefined : false), { panel: true })),
    hint('MisterHUB asks GitHub for its newest release. Nothing about you or this PC is sent.'));
}

async function checkUpdate() {
  if (S.updateCheck === 'checking') return;
  // Only the page with the button: another one may be being typed in by the time it's answered.
  const show = () => { if (S.sel.t === 'about') renderPanel(); };
  S.updateCheck = 'checking';
  show();
  try {
    const r = await MH.call('updateCheck', { force: true });
    S.update = r.newer;
    S.updateCheck = { latest: r.latest };
  } catch (e) {
    S.updateCheck = { error: e.message };
  }
  show();
}

/** Say where this window is, once it stays there a moment: after an update it opens there again. */
function noteAt() {
  clearTimeout(S.atTimer);
  S.atTimer = setTimeout(() => sayAt().catch(() => {}), 300);
}

async function sayAt() {
  clearTimeout(S.atTimer);
  if (!S.doc) return;
  const at = { profile: P().name, page: curPage(), sel: S.sel, side: S.side };
  const text = JSON.stringify(at);
  if (text === S.atSaid) return;
  S.atSaid = text;
  await MH.call('at', at);
}

/** Go where an earlier window was (`at`, from sayAt), as far as that's still there. */
function goBackTo(at) {
  const i = S.doc.profiles.findIndex((p) => p.name === at.profile);
  if (i >= 0) {
    S.p = i;
    if (Number.isInteger(at.page) && at.page > 0) (S.pageOf ||= {})[at.profile] = at.page;
  }
  const s = at.sel || {};
  const there = { key: s.i >= 0 && s.i < 15, keypad: true, base: true, dial: true, knob: s.pos in KNOBS, wheel: s.side in WHEELS, fader: Number.isInteger(s.n) }[s.t];
  if (!there && !isSheet(s)) return;
  S.sel = s;
  S.side = at.side === 'list' ? 'list' : 'edit';
  if (s.t === 'lighting' && s.m) S.lightModule = s.m;
}

async function installUpdate() {
  const v = S.update?.version;
  if (!v) return;
  // The window closes for the update: nothing may be left behind.
  if (S.doc) await saveWaiting();
  if (dirty()) {
    const ok = await modal({
      title: 'Update without your last changes?', text: 'Your last changes aren’t saved, and will be lost.',
      buttons: [{ label: 'Keep editing', value: false }, { label: 'Update now', value: true, kind: 'primary' }],
    });
    if (!ok) return;
  }
  try {
    await sayAt().catch(() => {}); // not worth stopping the update for
    await MH.call('updateInstall');
    setNotice('update', null);
    toast(`Downloading MisterHUB ${v}… Settings closes for the update, then opens again.`);
  } catch (e) {
    toast(e.message);
  }
}

/** The banner saying a newer MisterHUB is out. */
function updateBanner() {
  if (!S.update) return;
  setNotice('update', `MisterHUB ${S.update.version} is out.`, S.portable
    ? [{ label: tr('Download'), onclick: () => MH.call('updatePage') }]
    : [
      { label: tr('Update now'), onclick: () => installUpdate() },
      { label: tr('What’s new'), onclick: () => MH.call('updatePage') },
    ]);
}

/** Whether MisterHUB starts at sign-in, as the system has it; `on` changes that. */
async function autostart(on) {
  try {
    const is = await MH.call('autostart', on === undefined ? {} : { on });
    if (is === S.autostart) return;
    S.autostart = is;
  } catch (e) {
    toast(e.message);
  }
  if (S.sel.t === 'general') renderPanel();
}

function generalPanel() {
  const talk = S.doc.sounds?.push_to_talk || '';
  const talkProblem = h('div', { class: 'hint bad' }, talk ? comboProblem(talk) : '');
  const talkKeys = h('input', {
    type: 'text', class: 'mono', value: talk, placeholder: 'f13', spellcheck: 'false', 'aria-label': 'Keys to hold while a sound plays',
    oninput: (e) => {
      const v = e.target.value.trim();
      talkProblem.textContent = v ? tr(comboProblem(v) || '') : '';
      soundSetting('push_to_talk', v, false, 'sounds:talk');
    },
  });
  return [
    panelHead('General'),
    section('Start-up', field('Profile when MisterHUB starts', h('select', {
      'aria-label': 'Profile when MisterHUB starts',
      onchange: (e) => commit((d) => { d.profile = e.target.value; }, { panel: true }),
    }, S.doc.profiles.map((p) => h('option', { value: p.name, selected: p.name === startProfileName() }, raw(p.name))))),
    S.autostart === undefined ? null : toggle(S.os === 'windows' ? 'Start with Windows' : 'Start at sign-in', S.autostart, (on) => autostart(on))),
    section('Appearance', field('This window', seg(
      [['system', likeSystem()], ['light', 'Light'], ['dark', 'Dark']], theme(),
      (v) => commit((d) => setOrDel(d, 'theme', v === 'system' ? undefined : v), { panel: true }))),
    hint('Settings only: the hub keeps its own colors.'),
    field('Language', h('select', {
      'aria-label': 'Language',
      onchange: (e) => commit((d) => setOrDel(d, 'language', e.target.value === 'system' ? undefined : e.target.value), { panel: true }),
    }, [['system', null], ['en', 'English'], ...S.languages].map(([v, name]) => h('option', { value: v, selected: v === (S.doc.language || 'system') },
      v === 'system' ? likeSystem() : raw(name))))),
    hint(T.machine
      ? 'Machine-translated for now: a native speaker hasn’t checked it yet. Corrections are welcome on GitHub.'
      : 'For Settings, the tray menu and the words MisterHUB draws on the hub. Your own names and labels stay as you wrote them.'),
    imageField({
      label: 'Font for key titles', value: S.doc.font, what: 'font',
      set: (v) => commit((d) => setOrDel(d, 'font', v), { panel: true }),
    }), hint(S.os === 'windows' ? 'A .ttf or .otf file. Without one, MisterHUB uses a Windows font.' : 'A .ttf or .otf file. Without one, MisterHUB uses a system font.')),
    screensaverSection(),
    section('Presses', ...Object.entries({ hold: 'Hold after', double: 'Second press within' }).map(([k, label]) => {
      const [def, min, max] = TIMING[k];
      const v = S.doc.timing?.[`${k}_ms`];
      return field(label, h('div', { class: 'row' },
        h('div', { class: 'grow' }, h('input', {
          type: 'number', min, max, step: 50, value: v ?? '', placeholder: `${def}`, 'aria-label': label,
          onchange: (e) => {
            const raw = e.target.value.trim();
            const n = Math.round(Number(raw));
            if (raw && (Number.isNaN(n) || n < min || n > max)) { toast(`Use ${min} to ${max} ms.`); e.target.value = v ?? ''; return; }
            commit((d) => { d.timing ||= {}; setOrDel(d.timing, `${k}_ms`, raw ? n : undefined); if (!Object.keys(d.timing).length) delete d.timing; }, { panel: true });
          },
        })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, 'ms')));
    }), hint('For keys, knobs and the dial with something set for a hold or a double press. Empty means the usual time.')),
    section('Hub',
    S.os !== 'windows' ? null : toggle('Rest while the PC is locked', S.doc.rest_while_locked !== false,
      (on) => commit((d) => setOrDel(d, 'rest_while_locked', on ? undefined : false), { panel: true })),
    S.os !== 'windows' ? null : hint('Keys, knobs and the dial do nothing until you unlock it, on the hub and on a phone.'),
    S.os !== 'windows' ? null : field('Show on this PC’s screen', dropdown('Show on this PC’s screen', [
      ['off', 'Nothing'], ['levels', 'Levels the hub changes'], ['all', 'Levels and profiles'],
    ], S.doc.notices || 'levels', (v) => commit((d) => setOrDel(d, 'notices', v === 'levels' ? undefined : v), { panel: true }))),
    S.os !== 'windows' ? null : hint('A small note near the bottom of the screen, as you turn a knob or move a slider. It never gets in the way of clicks, games or full-screen talks.'),
    toggle('Warn when the base keeps the PC awake', S.doc.tilt_warning !== false,
      (on) => commit((d) => setOrDel(d, 'tilt_warning', on ? undefined : false), { panel: true })),
    hint('Standing at an angle, the base sends tilt reports that Windows counts as you using the PC, so it never sleeps. Lying flat, it stops. Turn this off if your hub stays on a stand.')),
    section('Sounds',
      S.os !== 'windows' ? null : soundOutput(S.doc.sounds?.output, (v) => soundSetting('output', v, true)),
      S.os !== 'windows' ? null : hint('For keys that play a sound. To let a call or a game hear them, install a virtual audio cable, pick it here, and choose the same cable as the microphone there.'),
      field('Keys to hold while a sound plays', h('div', { class: 'row' }, h('div', { class: 'grow' }, talkKeys), h('button', {
        class: 'btn small', onclick: () => startRecording(talkKeys, (combo) => { if (combo) soundSetting('push_to_talk', combo, true); }),
      }, 'Record')), talkProblem),
      hint('For push to talk: set the same keys in the call or game. Empty holds none.')),
    section('Weather',
      field('Place', h('input', {
        type: 'text', value: S.doc.weather?.place || '', placeholder: 'Berlin, or 52.52, 13.41', 'aria-label': 'Weather place',
        oninput: (e) => commit((d) => {
          const v = e.target.value.trim();
          if (v) { d.weather ||= {}; d.weather.place = v; } else delete d.weather;
        }, { panel: false, tag: 'weather:place' }),
      })),
      S.doc.weather?.place ? field('Units', seg([['celsius', '°C'], ['fahrenheit', '°F']], S.doc.weather.units || 'celsius',
        (u) => commit((d) => { setOrDel(d.weather, 'units', u === 'fahrenheit' ? u : undefined); }, { panel: true }))) : null,
      hint('For Weather tiles. The place goes to Open-Meteo (open-meteo.com, no account needed), which finds it and sends back the weather every ten minutes while a tile shows it.')),
  ];
}

/* ------------------------------------------------------------ connections */

/**
 * Signing in to Twitch (with a code typed on its page) or Discord (allowed in its own window):
 * the app's ID, and who is signed in.
 */
function signInSection(service, onOff, { idLabel, idName, placeholder, page, pageLabel, steps }) {
  const name = FOLLOWED[service];
  const at = S.doc[service];
  const kids = [onOff(`Use ${name}`, service, () => ({ client_id: '' }))];
  if (at) {
    loadWho(service);
    const who = S.who?.[service];
    const waiting = S.signing?.[service];
    const signIn = async () => {
      S.signing ||= {};
      const mine = S.signing[service] = { code: null };
      const current = () => S.signing[service] === mine;
      renderPanel();
      try {
        await saveWaiting();
        const args = { client_id: at.client_id || '' };
        let got;
        if (service === 'twitch') {
          const { code } = await MH.call('twitchSignIn', args);
          if (!current()) return;
          mine.code = code;
          renderPanel();
          got = await MH.call('twitchWait');
        } else got = await MH.call('discordSignIn', args);
        if (!current()) {
          // Allowed after all, once it was called off here.
          if (!S.signing[service]) await MH.call(`${service}SignOut`, args);
          return;
        }
        S.who[service] = got || '';
        S.discordAsked = false;
        S.discordSoundsAsked = false;
        toast(`Signed in to ${name}.`);
      } catch (e) {
        if (current()) toast(`${name}: ${tr(e.message)}`);
      } finally {
        if (current()) { delete S.signing[service]; renderPanel(); }
      }
    };
    kids.push(field(idLabel, h('input', {
      type: 'text', class: 'mono', value: at.client_id || '', placeholder, spellcheck: 'false', autocomplete: 'off', 'aria-label': idName,
      oninput: (e) => commit((d) => { d[service].client_id = e.target.value.trim(); }, { panel: false, tag: `${service}:id` }),
      onchange: () => renderPanel(),
    })));
    if (waiting) {
      kids.push(h('div', { class: 'field', role: 'status' }, waiting.code
        ? [hint('Twitch’s page is open in your browser. Check that it shows this code, and allow MisterHUB there:'), h('div', { class: 'sign-code' }, raw(waiting.code))]
        : hint(service === 'discord' ? 'Discord is asking whether to allow it: answer in Discord’s own window.' : 'Asking Twitch for a code…')),
      h('div', { class: 'row' }, h('button', { class: 'btn small', onclick: () => { delete S.signing[service]; if (service === 'twitch') MH.call('twitchSignOut', { client_id: '' }).catch(() => {}); renderPanel(); } }, 'Cancel')));
    } else if (who !== null && who !== undefined) {
      kids.push(h('div', { class: 'row' }, h('div', { class: 'grow' }, who ? `Signed in as ${who}` : 'Signed in'),
        h('button', {
          class: 'btn small', 'aria-label': `Sign out of ${name}`, onclick: () => MH.call(`${service}SignOut`, { client_id: at.client_id || '' })
            .then(() => { S.who[service] = null; S.discordChannels = null; S.discordSounds = null; toast(`Signed out of ${name}.`); renderPanel(); }).catch((e) => toast(`${name}: ${tr(e.message)}`)),
        }, 'Sign out')));
    } else {
      kids.push(h('div', { class: 'row' },
        h('button', { class: 'btn small primary', disabled: !at.client_id, 'aria-label': `Sign in to ${name}`, onclick: signIn }, 'Sign in'),
        h('button', { class: 'btn small', onclick: () => MH.call('openLink', { name: page }).catch((e) => toast(e.message)) }, pageLabel)));
    }
  }
  kids.push(...steps.map((s) => hint(s)));
  return section(name, ...kids);
}

/** Asked once a session, when an editor or the Connections page first wants them. */
function loadObsLists(force = false) {
  if (!S.doc.obs || (S.obsAsked && !force)) return;
  S.obsAsked = true;
  S.obsIn = {};
  saveWaiting().then(() => MH.call('obsLists', { address: S.doc.obs.address || '' }))
    .then((r) => { S.obsLists = r; renderPanel(); renderLibrary(); if (force) toast('OBS answered. Its scenes and sources are suggested as you type.'); }).catch((e) => { if (force) toast(`OBS: ${tr(e.message)}`); });
}
/** The names of what's in a scene, or of a source's filters: none until OBS has answered. */
function obsInside(what) {
  if (!S.doc.obs) return [];
  const key = JSON.stringify(what);
  S.obsIn ||= {};
  if (!S.obsIn[key]) {
    S.obsIn[key] = [];
    MH.call('obsInside', { address: S.doc.obs.address || '', ...what })
      .then((names) => { S.obsIn[key] = names || []; if (!busy()) renderPanel(); }).catch(() => { delete S.obsIn[key]; });
  }
  return S.obsIn[key];
}
/** Says what's missing for a key to do `what` (`open`, `allow`, `deny`) with a Claude Code session. */
function needsClaude(what) {
  if (!S.doc.claude?.enabled) return hint('Connect Claude Code under Settings › Connections first.', true);
  if (what !== 'open' && !S.doc.claude.answer) return hint('Switch on answering Claude from the hub under Settings › Connections first.', true);
  return null;
}
/** Which Claude Code session key `k` is for. */
function sessionField(k, i, edit) {
  const claude = k.show === 'claude' || [k.action, k.hold, k.double].some((a) => a?.claude !== undefined);
  if (!claude) return null;
  const kind = typeof k.session === 'number' ? 'number' : k.session === undefined ? 'any' : 'folder';
  return [
    field('Session', seg([['any', 'Any'], ['number', 'By number'], ['folder', 'By project']], kind,
      (v) => edit((kk) => setOrDel(kk, 'session', { any: undefined, number: 1, folder: 'project' }[v])))),
    kind === 'number' ? field('Number', h('input', {
      type: 'number', min: 1, max: 99, value: k.session, 'aria-label': 'Session number',
      onchange: (e) => {
        const n = Math.round(Number(e.target.value));
        if (!(n >= 1 && n <= 99)) { toast('Use 1 to 99.'); e.target.value = k.session; return; }
        edit((kk) => { kk.session = n; });
      },
    })) : null,
    kind === 'folder' ? field('Project folder', h('input', {
      type: 'text', value: k.session, spellcheck: 'false', 'aria-label': 'Project folder',
      onchange: (e) => {
        if (!e.target.value.trim()) { e.target.value = k.session; return; }
        edit((kk) => { kk.session = e.target.value.trim(); }, true, `key${i}:session`);
      },
    })) : null,
    hint({
      any: 'The session that wants you most: one that asks something, then one that failed or finished, then one that’s working.',
      number: 'Sessions are numbered from 1 as they start, and keep their number until they end.',
      folder: 'The folder’s name, or its whole path.',
    }[kind]),
  ];
}
/** Forget which session a key is for once it has nothing to do with one. */
function tidySession(k) {
  if (k.show !== 'claude' && ![k.action, k.hold, k.double].some((a) => a?.claude !== undefined)) delete k.session;
}

/** Says to turn a service on, or sign in to it, when an action for it couldn't work yet. */
function needsOn(service) {
  const name = FOLLOWED[service];
  if (!S.doc[service]) return hint(`Turn ${name} on under Settings › Connections first.`, true);
  if (service === 'streamlabs') return null;
  loadWho(service);
  return S.who?.[service] === null ? hint(`Sign in to ${name} under Settings › Connections first.`, true) : null;
}
function loadSlLists(force = false) {
  if (!S.doc.streamlabs || (S.slAsked && !force)) return;
  S.slAsked = true;
  MH.call('streamlabsLists').then((r) => {
    S.slLists = r;
    if (force) toast('Streamlabs Desktop answered.');
    if (force || !busy()) renderPanel();
    renderLibrary();
  }).catch((e) => { if (force) toast(e.message); });
}
function loadDiscordChannels(force = false) {
  if (!S.doc.discord?.client_id || (S.discordAsked && !force)) return;
  S.discordAsked = true;
  MH.call('discordChannels', { client_id: S.doc.discord.client_id })
    .then((r) => { S.discordChannels = r; renderPanel(); }).catch((e) => { if (force) toast(`Discord: ${tr(e.message)}`); });
}
/** The sounds of Discord's soundboard. One that doesn't tell leaves the choice out. */
function loadDiscordSounds(force = false) {
  if (!S.doc.discord?.client_id || (S.discordSoundsAsked && !force)) return;
  S.discordSoundsAsked = true;
  MH.call('discordSounds', { client_id: S.doc.discord.client_id })
    .then((r) => { S.discordSounds = r; if (force || !busy()) renderPanel(); }).catch((e) => { if (force) toast(`Discord: ${tr(e.message)}`); });
}
/** Who is signed in to Twitch or Discord: a name, null for nobody, undefined until it's known. */
function loadWho(service, force = false) {
  S.who ||= {};
  S.whoAsked ||= {};
  const id = S.doc[service]?.client_id || '';
  if (S.whoAsked[service] === id && !force) return;
  S.whoAsked[service] = id;
  MH.call(`${service}Who`, { client_id: id })
    .then((name) => { S.who[service] = name ?? null; if (!busy()) renderPanel(); }).catch(() => {});
}
/** Picks something of Home Assistant's by its id, from a list once that's known. */
function entityField(value, example, set, who) {
  loadHaEntities();
  return field('Entity', h('input', {
    type: 'text', class: 'mono', value: value || '', list: 'ha-entities-of', placeholder: example, spellcheck: 'false', 'aria-label': who ? `${who}: entity` : 'Entity',
    onchange: (e) => {
      const v = e.target.value.trim().toLowerCase();
      if (v && !/^[a-z0-9_]+\.[a-z0-9_]+$/.test(v)) { toast('Entities look like light.desk.'); e.target.value = value || ''; return; }
      set(v || undefined);
    },
  }), h('datalist', { id: 'ha-entities-of' }, (S.haEntities || []).map((x) => h('option', { value: x.id }, raw(x.name)))));
}
/** Put what Home Assistant has in the lists of suggestions on show, without drawing the panel
 * again under someone who's typing. */
function fillEntities() {
  for (const list of document.querySelectorAll('datalist[id^="ha-"]')) {
    const all = (S.haEntities || []).filter((x) => list.id !== 'ha-lights' || x.id.startsWith('light.'));
    list.replaceChildren(...all.map((x) => h('option', { value: x.id }, raw(x.name))));
  }
}
/** How often Settings asks Home Assistant again, in milliseconds. */
const HA_AGAIN = 20000;
function loadHaEntities(force = false, again = false) {
  if (!S.doc.home_assistant?.url) return;
  // Again after a while: for the readings on keys, and when it couldn't be asked.
  if (!force && (S.haAsking || Date.now() - (S.haAsked || 0) < (S.haEntities && !again ? Infinity : HA_AGAIN))) return;
  S.haAsked = Date.now();
  S.haAsking = true;
  const first = !S.haEntities;
  // The address has to be saved first; it is, once it answered.
  (first ? saveWaiting() : Promise.resolve()).then(() => MH.call('haEntities', { url: S.doc.home_assistant.url }))
    .then((r) => {
      S.haEntities = r;
      if (force || (first && !busy())) renderPanel(); else fillEntities();
      refreshLive();
      if (force) toast('Home Assistant answered. Its entities are suggested as you type.');
    }).catch((e) => { if (force) toast(`Home Assistant: ${tr(e.message)}`); })
    .finally(() => { S.haAsking = false; });
}
function loadMidiOutputs() {
  if (S.midiAsked) return;
  S.midiAsked = true;
  MH.call('midiOutputs').then((r) => { S.midiOutputs = r; renderPanel(); }).catch(() => {});
}
function loadSecrets(force = false) {
  if (S.secrets && !force) return;
  S.secrets ||= {};
  Promise.all(['obs', 'home_assistant'].map((name) => MH.call('secretHas', { name }).then((has) => { S.secrets[name] = has; })))
    .then(() => renderPanel()).catch(() => {});
}

/** A password or token field: typed here, sent to MisterHUB's encrypted store, never shown again. */
function secretField(label, name, placeholder) {
  // What's typed stays until it's saved, however often the page is drawn again.
  S.typed ||= {};
  const input = h('input', { type: 'password', value: S.typed[name] || '', oninput: (e) => { S.typed[name] = e.target.value; }, placeholder: S.secrets?.[name] ? 'Saved; type to replace it' : placeholder, autocomplete: 'off', 'aria-label': label });
  const save = async (value) => {
    try {
      await MH.call('secretSet', { name, value });
      input.value = S.typed[name] = '';
      S.secrets[name] = !!value;
      if (name === 'home_assistant') S.haAsked = 0;
      toast(value ? `${label} saved.` : `${label} forgotten.`);
      renderPanel();
    } catch (e) { toast(`Couldn’t save it: ${tr(e.message)}`); }
  };
  return [field(label, h('div', { class: 'row' }, h('div', { class: 'grow' }, input),
    h('button', { class: 'btn small', onclick: () => { if (input.value.trim()) save(input.value.trim()); } }, 'Save'),
    S.secrets?.[name] ? h('button', { class: 'btn small', onclick: () => save('') }, 'Forget') : null)), input];
}

/** Try a connection, with the password or token in the box when one was typed. */
async function tryConnection(command, args, what) {
  try {
    await saveWaiting();
    const said = tr(await MH.call(command, args));
    toast(args.password || args.token ? [said, tr('Press Save to keep what you typed.')].join(' ') : said);
  } catch (e) { toast(`${what}: ${tr(e.message)}`); }
}

/** Where Claude Code stands: read each time the page is opened, as its settings change outside. */
function loadClaude() {
  if (S.claudeAsked) return;
  S.claudeAsked = true;
  MH.call('claude').then((r) => { S.claude = r; }, (e) => { S.claude = { problem: String(e.message || e) }; })
    .then(() => { if (!busy()) renderPanel(); });
}

/** Claude Code's sessions on keys: entries in its own settings, shown before they're added. */
function claudeSection() {
  loadClaude();
  const c = S.claude;
  const on = S.doc.claude?.enabled === true;
  const about = hint('Keys then show what each Claude Code session is doing: working, done, or waiting for you. Press one to go to its window. Your prompts and Claude’s answers never reach MisterHUB, and nothing leaves this computer.');
  const title = 'Claude Code';
  if (!c) return section(title, hint('Looking for Claude Code…'), about);
  const run = async (what, then) => {
    try { S.claude = await MH.call(what) || c; then(); } catch (e) { toast(`Claude Code: ${tr(String(e.message || e))}`); }
    renderPanel();
    renderLibrary();
  };
  const connect = async () => {
    const ok = await modal({
      title: 'Connect Claude Code?',
      wide: true,
      buttons: [{ label: 'Cancel', value: false }, { label: 'Connect', value: true, kind: 'primary' }],
      body: () => [
        h('p', null, 'MisterHUB adds the entries below to Claude Code’s own settings. With them, Claude Code tells MisterHUB when a session starts, works, asks something or ends.'),
        h('p', null, 'Everything else in the file stays as it is. A copy of it is kept beside it first, and Disconnect takes the entries out again.'),
        field('The file', h('div', { class: 'path mono' }, raw(c.file))),
        field('What is added', h('pre', { class: 'code claude-adds', tabindex: '0', 'aria-label': 'What is added' }, raw(c.adds))),
      ],
    });
    if (!ok) return;
    await run('claudeConnect', () => {
      commit((d) => { d.claude = { ...d.claude, enabled: true }; });
      toast('Claude Code is connected. Sessions show up from their next step on.');
    });
  };
  const disconnect = () => run('claudeDisconnect', () => { commit((d) => { delete d.claude; }); toast('Claude Code is disconnected.'); });
  const button = (label, what, primary) => h('button', { class: `btn small${primary ? ' primary' : ''}`, onclick: what }, label);
  if (c.problem) return section(title, hint(c.problem, true), h('div', { class: 'row' }, button('Look again', () => { S.claudeAsked = false; S.claude = null; renderPanel(); }), on ? button('Turn off', () => { commit((d) => { delete d.claude; }, { panel: true }); }) : null), about);
  if (on && c.connected) {
    return section(title,
      h('div', { class: 'row' }, h('div', { class: 'grow' }, h('strong', null, 'Connected')), button('Disconnect', disconnect)),
      c.off ? hint('Claude Code’s settings have all hooks switched off (disableAllHooks), so it tells MisterHUB nothing.', true) : null,
      toggle('Answer Claude from the hub', S.doc.claude.answer === true, (now) => commit((d) => { setOrDel(d.claude, 'answer', now || undefined); }, { panel: true })),
      hint('Lets keys allow or deny what Claude asks to do. Allow takes two presses: the first shows the request on the key, all of it. Changes to files, and what doesn’t fit on the key, are only allowed in Claude Code. It asks in its own window as well, and whichever is answered first counts.'),
      about);
  }
  if (!c.found && c.connected == null) return section(title, hint('Claude Code isn’t on this computer, or was never opened.'), about);
  return section(title,
    c.connected === false ? hint('Claude Code’s settings name another copy of MisterHUB, or an older one. Connect again to use this one.', true)
      : on ? hint('MisterHUB’s entries are gone from Claude Code’s settings. Connect again to put them back.', true) : null,
    h('div', { class: 'row' }, button('Connect…', connect, true), c.connected != null || on ? button('Disconnect', disconnect) : null),
    about);
}

function connectionsPanel() {
  loadSecrets();
  loadMidiOutputs();
  const onOff = (label, key, fresh) => toggle(label, S.doc[key],
    (on) => commit((d) => { if (on) d[key] = fresh(); else delete d[key]; }, { panel: true }));

  // An address beyond the home network, reached without encryption (http:// or ws://).
  const plainRemote = (url, scheme) => (url || '').startsWith(`${scheme}://`)
    && !new RegExp(`^${scheme}://(localhost|127\\.|\\[::1\\]|10\\.|192\\.168\\.|172\\.(1[6-9]|2\\d|3[01])\\.|[^/:]+\\.local\\b|homeassistant\\b)`).test(url);

  const obs = S.doc.obs;
  const [obsPassword, obsInput] = secretField('Password', 'obs', 'From OBS’s connect info');
  const obsKids = [onOff('Use OBS Studio', 'obs', () => ({}))];
  if (obs) {
    obsKids.push(field('Address', h('input', {
      type: 'text', class: 'mono', value: obs.address || '', placeholder: 'ws://127.0.0.1:4455', spellcheck: 'false', 'aria-label': 'OBS address',
      oninput: (e) => commit((d) => setOrDel(d.obs, 'address', e.target.value.trim() || undefined), { panel: false, tag: 'obs:address' }),
    })), obsPassword,
    h('div', { class: 'row' }, h('button', { class: 'btn small', onclick: () => tryConnection('obsTest', { address: obs.address || '', password: obsInput.value.trim() || null }, 'OBS') }, 'Test'),
      h('button', { class: 'btn small', onclick: () => loadObsLists(true) }, 'Fetch scenes')));
    if (plainRemote(obs.address, 'ws')) {
      obsKids.push(hint('This address isn’t on your home network and isn’t wss://, so the password would cross the internet unencrypted. OBS doesn’t encrypt by itself: reach it through a TLS proxy and use wss://.', true));
    }
  }
  obsKids.push(hint('In OBS 28 or later: Tools › WebSocket Server Settings, tick Enable WebSocket server, then Show Connect Info for the password. Keys can then record, stream, switch scenes, show sources and mute them, and have a dot while what they do is on.'));

  const ha = S.doc.home_assistant;
  const [haToken, haInput] = secretField('Access token', 'home_assistant', 'A long-lived access token');
  const haKids = [onOff('Use Home Assistant', 'home_assistant', () => ({ url: 'http://homeassistant.local:8123' }))];
  if (ha) {
    haKids.push(field('Address', h('input', {
      type: 'text', class: 'mono', value: ha.url || '', placeholder: 'http://homeassistant.local:8123', spellcheck: 'false', 'aria-label': 'Home Assistant address',
      oninput: (e) => commit((d) => { d.home_assistant.url = e.target.value.trim(); }, { panel: false, tag: 'ha:url' }),
    })), haToken,
    h('div', { class: 'row' }, h('button', { class: 'btn small', onclick: () => tryConnection('haTest', { url: ha.url || '', token: haInput.value.trim() || null }, 'Home Assistant') }, 'Test'),
      h('button', { class: 'btn small', onclick: () => loadHaEntities(true) }, 'Fetch entities')));
    if (plainRemote(ha.url, 'http')) {
      haKids.push(hint('This address isn’t on your home network and isn’t https://, so the token would cross the internet unencrypted. Use https:// for a remote address.', true));
    }
  }
  haKids.push(hint('Make the token in Home Assistant: your profile › Security › Long-lived access tokens › Create token. MisterHUB keeps it encrypted for your Windows account, not in the config file, so sharing a config or profile never shares it.'));

  const outs = S.midiOutputs;
  const midiSel = h('select', { 'aria-label': 'MIDI output to test' }, (outs || []).map((o) => h('option', { value: o }, o)));
  const midiKids = [
    outs?.length ? field('MIDI outputs on this PC', h('div', { class: 'row' }, h('div', { class: 'grow' }, midiSel),
      h('button', { class: 'btn small', onclick: () => MH.call('midiTest', { device: midiSel.value }).then(() => toast('Played middle C.')).catch((e) => toast(`MIDI: ${tr(e.message)}`)) }, 'Play a note')))
      : hint(outs ? 'This PC has no MIDI outputs.' : 'Looking for MIDI outputs…'),
    hint('Keys and knobs can send notes, control changes and program changes. To reach a music app, install a virtual port such as loopMIDI, send to it, and pick it as an input in the app.'),
  ];

  return [
    panelHead('Connections', 'OBS, Streamlabs, Twitch, Discord, Claude Code, Home Assistant and MIDI'),
    section('OBS Studio', ...obsKids),
    section('Streamlabs Desktop',
      onOff('Use Streamlabs Desktop', 'streamlabs', () => ({})),
      S.doc.streamlabs ? h('div', { class: 'row' }, h('button', { class: 'btn small', 'aria-label': 'Fetch scenes from Streamlabs Desktop', onclick: () => loadSlLists(true) }, 'Fetch scenes')) : null,
      hint('Nothing to set up: with Streamlabs Desktop open on this computer, keys can stream, record, save a replay, switch scenes, show sources and mute them, and have a dot while what they do is on.')),
    signInSection('twitch', onOff, {
      idLabel: 'Client ID', idName: 'Twitch client ID', placeholder: 'From Twitch’s developer console', page: 'twitch_apps', pageLabel: 'Get a client ID',
      steps: ['Keys can clip, mark a moment, run or put off ads, talk in your chat and switch its modes.',
        ...(S.doc.twitch ? ['To get a client ID, register an application on Twitch’s developer page: any name, http://localhost as the redirect address, any category, and Public as the client type. Then copy its client ID here. It isn’t a secret.'] : [])],
    }),
    signInSection('discord', onOff, {
      idLabel: 'Application ID', idName: 'Discord application ID', placeholder: 'From Discord’s developer page', page: 'discord_apps', pageLabel: 'Get an application ID',
      steps: ['Keys can mute, deafen, switch to push to talk and join voice channels, in Discord’s desktop app.',
        ...(S.doc.discord ? ['To get an application ID, make a new application on Discord’s developer page. Under OAuth2, switch on Public Client, add the redirect http://localhost and save. Then copy the application ID here. It isn’t a secret.'] : [])],
    }),
    claudeSection(),
    section('Home Assistant', ...haKids),
    section('MIDI', ...midiKids),
  ];
}

/** Look for phones that were linked or connected, now and every two seconds while they're on show. */
function watchPhones() {
  if (S.phonesTimer) return;
  const look = async () => {
    const r = await MH.call('phones').catch(() => null);
    const on = S.sel.t === 'screens' && S.doc.on_screen?.phones;
    S.phonesTimer = on ? setTimeout(look, 2000) : null;
    if (!on) { S.phones = S.invite = null; return; }
    if (!r) return;
    const had = S.phones;
    const fresh = had && r.phones.find((p) => !had.phones.some((x) => x.id === p.id));
    const late = S.invite && Date.now() > S.invite.until;
    if (fresh) toast(`${tr(fresh.name)} is linked.`);
    if (fresh || late) S.invite = null;
    S.phones = r;
    if ((fresh || late || JSON.stringify(had) !== JSON.stringify(r)) && !busy()) renderPanel();
  };
  S.phonesTimer = setTimeout(look, 0);
}

async function invitePhone(address) {
  try {
    const r = await MH.call('phoneInvite', { address });
    S.invite = { ...r, address, until: Date.now() + r.seconds * 1000 };
  } catch (e) { toast(e.message); }
  renderPanel();
}

/** The hub in a window on this computer, and on phones. */
function screensPanel() {
  const on = !!S.doc.on_screen?.phones;
  const kids = [toggle('Phones and tablets', on, (now) => commit((d) => {
    d.on_screen ||= {};
    setOrDel(d.on_screen, 'phones', now || undefined);
    if (!Object.keys(d.on_screen).length) delete d.on_screen;
  }, { panel: true }))];
  if (on) {
    watchPhones();
    const { phones, addresses, listening, problem } = S.phones || { phones: [], addresses: [] };
    const invite = S.invite;
    if (problem) kids.push(hint(`Phones can’t connect: ${problem}`, true));
    else if (S.phones && !addresses.length) kids.push(hint('This computer isn’t on a home network now, so a phone can’t reach it.', true));
    else if (!listening) kids.push(hint('Waiting for MisterHUB to listen for phones…'));
    const address = addresses.includes(S.phoneAddress) ? S.phoneAddress : addresses[0];
    if (addresses.length > 1) {
      kids.push(field('This computer’s address', h('select', { 'aria-label': 'This computer’s address', onchange: (e) => { S.phoneAddress = e.target.value; if (invite) invitePhone(e.target.value); else renderPanel(); } },
        addresses.map((a) => h('option', { value: a, selected: a === address }, raw(a)))),
      hint('It’s on more than one network: pick the address on the phone’s.')));
    }
    if (invite) {
      const code = document.createElement('template');
      code.innerHTML = `<svg viewBox="-3 -3 ${invite.size + 6} ${invite.size + 6}" shape-rendering="crispEdges" aria-hidden="true"><path fill="#fff" d="M-3-3h${invite.size + 6}v${invite.size + 6}h-${invite.size + 6}z"/><path d="${invite.path}"/></svg>`;
      const link = h('div', { class: 'path' }, raw(invite.url));
      kids.push(h('div', { class: 'invite' }, h('div', { class: 'qr' }, code.content.firstChild),
        h('div', { class: 'grow' },
          hint('Point the phone’s camera at this and open the link. The phone must be on the same network, such as the same Wi-Fi.'),
          h('div', { class: 'image-field' }, link),
          h('div', { class: 'row' }, h('button', { class: 'btn small', onclick: () => copyText(invite.url, link) }, 'Copy link'),
            h('button', { class: 'btn small', onclick: () => { S.invite = null; MH.call('phoneCancel').catch((e) => toast(e.message)); renderPanel(); } }, 'Cancel')),
          hint('It works once, within 10 minutes. After that the phone stays linked: add the page to its home screen to open it like an app.'))));
    } else {
      kids.push(h('div', { class: 'row' }, h('button', { class: 'btn small primary', disabled: !listening || !address, onclick: () => invitePhone(address) }, 'Link a phone')));
    }
    const day = (s) => new Date(s * 1000).toLocaleDateString(dates(), { dateStyle: 'medium' });
    kids.push(...phones.map((p) => h('div', { class: 'row backup' },
      h('div', { class: 'grow' }, p.name, h('span', { class: 'hint', style: { marginTop: 0, marginLeft: '8px' } }, `Last used ${day(p.seen)}`)),
      h('button', {
        class: 'btn small', 'aria-label': `Remove ${tr(p.name)}`,
        onclick: async () => {
          await MH.call('phoneRemove', { id: p.id }).catch((e) => toast(e.message));
          if (S.phones) S.phones.phones = S.phones.phones.filter((x) => x.id !== p.id);
          renderPanel();
        },
      }, 'Remove'))));
    kids.push(hint(S.os === 'windows'
      ? 'When Windows asks whether MisterHUB may use the network, allow private networks. Without that, phones can’t reach it.'
      : 'If a firewall runs on this computer, it has to let MisterHUB be reached.'));
  }
  kids.push(hint('A linked phone can press every key. What’s shown and pressed is encrypted on the way, but still use this only on a network you trust, never on public Wi-Fi, and remove phones you no longer use.'));
  return [
    panelHead('Phone & Screen', 'The hub on this computer’s screen, or on a phone or tablet'),
    section('On this screen',
      h('div', { class: 'row' }, h('button', { class: 'btn small primary', onclick: () => MH.call('onScreen').catch((e) => toast(e.message)) }, 'Show the hub on screen')),
      hint('A small window with the keys, the dial and the knobs, which works with or without a hub. It stays on top of other windows, and typing still goes to the app you’re in.'),
      hint('It’s in the tray icon’s menu too.')),
    section('On a phone', ...kids),
  ];
}

/** What most people never need: scripts and AI assistants, backups, the config file. */
function advancedPanel() {
  return [
    panelHead('Advanced', 'Scripts and AI assistants, backups, the config file and the modules'),
    apiSection(),
    backupSection(),
    modulesSection(),
    section('Config file', h('div', { class: 'image-field' }, h('div', { class: 'path' }, S.path)),
      h('div', { class: 'row', style: { marginTop: '10px' } },
        h('button', { class: 'btn small', onclick: () => MH.call('openConfig') }, 'Open in Notepad'),
        h('button', { class: 'btn small', onclick: () => reloadFromFile() }, 'Reload from file')),
      hint('Saving keeps the comments in the file. The previous version is kept as config.toml.bak.')),
  ];
}
/** Who makes MisterHUB, its license, where to ask for help, and a way to give when there is one. */
function aboutPanel() {
  const link = (name, label, primary) => h('button', {
    class: `btn small${primary ? ' primary' : ''}`, onclick: () => MH.call('openLink', { name }).catch((e) => toast(e.message)),
  }, label);
  return [
    panelHead('About'),
    h('div', { class: 'about-head' },
      h('span', { class: 'logo big', 'aria-hidden': 'true' }),
      h('div', null,
        h('div', { class: 'about-name' }, `MisterHUB ${S.version}`),
        h('div', { class: 'hint', style: { marginTop: '2px' } }, 'Open-source software for the Cooler Master MasterHUB. No account, and nothing about you is sent anywhere.'))),
    updatesSection(),
    S.donate ? section('Support MisterHUB',
      hint('MisterHUB is free and made in spare time. If it’s useful to you, a donation helps keep it going.'),
      h('div', { class: 'row', style: { marginTop: '10px' } }, link('donate', 'Donate', true))) : null,
    section('Help and ideas',
      hint('Questions, problems and ideas are welcome on GitHub.'),
      h('div', { class: 'row', style: { marginTop: '10px' } }, link('issues', 'Report a problem'), link('project', 'Project page'),
        h('button', { class: 'btn small', onclick: () => startTour() }, 'Show the tour again'))),
    section('License',
      hint('Free and open source: use, change and share it under the MIT license or the Apache License 2.0, whichever you prefer.'),
      h('div', { class: 'row', style: { marginTop: '10px' } }, link('license', 'License'),
        S.notices ? h('button', { class: 'btn small', onclick: () => MH.call('openNotices').catch((e) => toast(e.message)) }, 'Third-party notices') : null)),
    section('Thanks',
      hint('HubDeck checked the module slots on real hardware and inspired many features. Icons are Tabler Icons.')),
    h('div', { class: 'hint about-foot' }, 'MisterHUB is not made, endorsed or supported by Cooler Master.'),
  ];
}

/** What the keypad and dial screens do when the hub is left alone. */
function screensaverSection() {
  const s = S.doc.screensaver;
  const show = s ? s.show || 'dim' : 'never';
  const set = (fn, opts = { panel: true }) => commit((d) => { d.screensaver ||= {}; fn(d.screensaver); }, opts);
  const number = (label, key, min, max, placeholder, unit) => field(label, h('div', { class: 'row' },
    h('div', { class: 'grow' }, h('input', {
      type: 'number', min, max, value: s[key] ?? '', placeholder, 'aria-label': label,
      onchange: (e) => {
        const raw = e.target.value.trim();
        const n = Math.round(Number(raw));
        if (raw && (Number.isNaN(n) || n < min || n > max)) { toast(`Use ${min} to ${max}.`); e.target.value = s[key] ?? ''; return; }
        set((x) => setOrDel(x, key, raw ? n : undefined));
      },
    })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, unit)));
  return section('Screensaver',
    field('When the hub is left alone', seg(
      [['never', 'Never'], ['dim', 'Dim'], ['off', 'Off'], ['clock', 'Clock'], ['picture', 'Picture']], show,
      (v) => commit((d) => {
        if (v === 'never') { delete d.screensaver; return; }
        d.screensaver ||= {};
        d.screensaver.show = v;
        if (v !== 'picture') delete d.screensaver.image;
      }, { panel: true }))),
    s ? number('After', 'after', 1, 240, '10', 'minutes') : null,
    s && show !== 'off' ? number('Brightness meanwhile', 'brightness', 0, 100, show === 'dim' ? '10' : 'As set', '%') : null,
    s && show === 'picture' ? imageField({ label: 'Picture', value: s.image, set: (v) => set((x) => setOrDel(x, 'image', v)) }) : null,
    hint(!s ? 'The keypad and dial screens stay as they are.'
      : show === 'clock' ? 'The time across the keys and on the dial, until the next touch.'
      : show === 'picture' ? 'On the dial (a GIF plays there) and spread across the keys, until the next touch.'
      : show === 'off' ? 'The screens go dark until the next touch.'
      : 'The screens dim until the next touch.'),
    s ? hint('The touch that wakes the hub does nothing else, so a key is never pressed by accident.') : null);
}

/** Copies of the config MisterHUB keeps, to put one back. */
function backupSection() {
  if (!S.backups) {
    S.backups = [];
    MH.call('backups').then((list) => { S.backups = list || []; if (!busy()) renderPanel(); }).catch(() => {});
  }
  const when = (ms) => new Date(ms).toLocaleString(dates(), { dateStyle: 'medium', timeStyle: 'short' });
  const rows = S.backups.slice(0, 8).map((b) => h('div', { class: 'row backup' },
    h('div', { class: 'grow' }, when(b.when), h('span', { class: 'hint', style: { marginTop: 0, marginLeft: '8px' } }, `${Math.max(1, Math.round(b.bytes / 1024))} KB`)),
    h('button', { class: 'btn small', onclick: () => restoreBackup(b) }, 'Put back')));
  return section('Backups', rows,
    h('div', { class: 'row', style: { marginTop: '10px' } },
      h('button', { class: 'btn small', onclick: async () => { S.backups = await MH.call('backupNow'); renderPanel(); toast('Backed up.'); } }, 'Back up now'),
      h('button', { class: 'btn small', onclick: () => MH.call('openBackups') }, 'Open folder')),
    hint(`MisterHUB keeps a copy of the config each day you change something, up to ${30}. Pictures aren’t copied; they stay where they are.`));
}

async function restoreBackup(b) {
  await saveWaiting();
  const ok = await modal({
    title: 'Put this backup back?',
    text: `The config goes back to how it was on ${new Date(b.when).toLocaleString(dates())}. The way it is now is kept as a backup too, so this can be undone the same way.`,
    list: dirty() ? ['Your last changes aren’t saved, and will be lost.'] : null,
    buttons: [{ label: 'Cancel', value: false }, { label: 'Put back', value: true, kind: 'primary' }],
  });
  if (!ok) return;
  try {
    await MH.call('restoreBackup', { file: b.file });
  } catch (e) {
    await modal({ title: 'Couldn’t put it back', text: String(e.message || e), buttons: [{ label: 'OK', value: null, kind: 'primary' }] });
    return;
  }
  S.backups = null;
  await load();
  toast('Backup put back.');
}

const WHEN = [
  ['mic_muted', 'The microphone is muted'], ['muted', 'The sound is muted'],
  ['mic_in_use', 'An app is using a microphone'], ['camera_in_use', 'An app is using a camera'],
  ['playing', 'Something is playing'], ['timer_running', 'The timer is going'], ['timer_done', 'The timer just ran out'],
  ['obs_recording', 'OBS is recording'], ['obs_streaming', 'OBS is streaming'],
  ['streamlabs_recording', 'Streamlabs is recording'], ['streamlabs_streaming', 'Streamlabs is streaming'],
  ['discord_muted', 'You’re muted in Discord'], ['discord_deafened', 'You’re deafened in Discord'], ['discord_in_voice', 'You’re in a Discord call'],
  ['app', 'An app is in front'], ['time', 'It’s a certain time of day'], ['pinned', 'The hub stays on its profile'], ['locked', 'The PC is locked'],
  ['claude_needs_you', 'Claude Code needs you'], ['claude_working', 'Claude Code is working'], ['claude_done', 'Claude Code has finished'],
  ['cpu_over', 'The CPU is busy'], ['ram_over', 'Memory is filling up'], ['gpu_over', 'The GPU is busy'],
  ['cpu_temp_over', 'The CPU is hot'], ['gpu_temp_over', 'The GPU is hot'], ['battery_under', 'The battery is low'],
  ['home', 'On in Home Assistant'],
  ['always', 'Always'],
];
/** What those that go by something start out as: [value, least, most, unit]. */
const WHEN_LEVELS = {
  cpu_over: [80, 1, 99, '%'], ram_over: [85, 1, 99, '%'], gpu_over: [80, 1, 99, '%'],
  cpu_temp_over: [85, 1, 120, '°C'], gpu_temp_over: [80, 1, 120, '°C'], battery_under: [20, 1, 100, '%'],
};
/** Which of WHEN a condition is, and a new one of that kind. */
const whenKind = (w) => (w && typeof w === 'object' ? Object.keys(w)[0] : w);
function newWhen(kind) {
  if (kind === 'app') return { app: (P().apps || []).map(normalApp).find(Boolean) || 'spotify' };
  if (kind === 'time') return { time: '22:00-07:00' };
  if (kind === 'home') return { home: { entity: S.haEntities?.find((x) => x.id.startsWith('light.'))?.id || 'light.desk' } };
  return WHEN_LEVELS[kind] ? { [kind]: WHEN_LEVELS[kind][0] } : kind;
}

/** The app, the hours or the level a condition goes by. */
function whenFields(w, who, tag, set) {
  const kind = whenKind(w);
  if (kind === 'app') {
    loadOpenApps();
    return field('App', h('input', {
      type: 'text', value: w.app, placeholder: 'obs64, or chrome: YouTube', spellcheck: 'false', 'aria-label': `${who}: app`, list: 'open-apps-when',
      onchange: (e) => {
        const rule = normalApp(e.target.value);
        if (!rule) { toast('Give a program name, such as obs64 or chrome: YouTube.'); e.target.value = w.app; return; }
        set({ app: rule }, true, null);
      },
    }), h('datalist', { id: 'open-apps-when' }, (S.openApps || []).map((x) => h('option', { value: x.exe }, x.title))));
  }
  if (kind === 'home') {
    return [
      entityField(w.home.entity, 'light.desk', (v) => { if (v) set({ home: { ...w.home, entity: v } }, true, null); else renderPanel(); }, who),
      field('Its state', h('input', {
        type: 'text', class: 'mono', value: w.home.is || '', placeholder: raw('on'), spellcheck: 'false', 'aria-label': `${who}: state`,
        onchange: (e) => { const v = { ...w.home }; setOrDel(v, 'is', e.target.value.trim() || undefined); set({ home: v }, true, null); },
      }), hint(S.doc.home_assistant ? 'Empty: whenever it’s on, open, playing or home. Or one state as Home Assistant writes it, such as heat or not_home.' : 'Set up Home Assistant under Settings › Connections first.', !S.doc.home_assistant)),
    ];
  }
  if (kind === 'time') {
    const [from, to] = String(w.time).split('-').map((x) => x.trim().padStart(5, '0'));
    const at = { from, to };
    const box = (which, label) => h('input', {
      type: 'time', value: at[which], 'aria-label': `${who}: ${label}`,
      onchange: (e) => {
        const next = { ...at, [which]: e.target.value };
        if (!e.target.value || next.from === next.to) { toast('Pick two different times.'); e.target.value = at[which]; return; }
        set({ time: `${next.from}-${next.to}` }, true, null);
      },
    });
    return field('Between', h('div', { class: 'row hours' }, box('from', 'from'), h('span', { class: 'hint' }, 'and'), box('to', 'to')));
  }
  const level = WHEN_LEVELS[kind];
  if (!level) return null;
  const [, min, max, unit] = level;
  return field(kind === 'battery_under' ? 'Below' : 'Over', h('div', { class: 'row' },
    h('div', { class: 'grow' }, h('input', {
      type: 'number', min, max, step: 1, value: w[kind], 'aria-label': `${who}: level`,
      oninput: (e) => { const n = Math.round(Number(e.target.value)); if (n >= min && n <= max) set({ [kind]: n }, false, tag); },
    })), h('span', { class: 'hint', style: { marginTop: 0, minWidth: '54px' } }, unit)));
}
const LIGHTS = [['all', 'All LEDs'], ['base', 'The base'], ['knobs', 'The knobs'], ['sliders', 'The faders']];

/** Status lights: LEDs that show what's going on, over the profiles' lighting. */
function statusSection() {
  const list = S.doc.status_lights || [];
  const edit = (fn, structural = true, tag = null) => commit((d) => {
    d.status_lights ||= [];
    fn(d.status_lights);
    if (!d.status_lights.length) delete d.status_lights;
  }, { panel: structural, tag });
  const rows = list.map((s, j) => {
    const at = (fn, structural, tag) => edit((l) => fn(l[j]), structural, tag);
    const bmode = s.brightness === 'volume' || s.brightness === 'mic' ? s.brightness : (s.brightness === undefined ? 'profile' : 'fixed');
    return h('div', { class: 'status-light' },
      h('div', { class: 'row' },
        h('div', { class: 'step-n' }, `${j + 1}`),
        h('div', { class: 'grow' }, h('select', { 'aria-label': `Status light ${j + 1}: when`, onchange: (e) => at((o) => { o.when = newWhen(e.target.value); }) },
          WHEN.map(([v, label]) => h('option', { value: v, selected: v === whenKind(s.when) }, label)))),
        h('button', { class: 'icon-btn', title: 'Move up', 'aria-label': `Move status light ${j + 1} up`, disabled: j === 0, onclick: () => edit((l) => l.splice(j - 1, 0, ...l.splice(j, 1))) }, '\u2191'),
        h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': `Remove status light ${j + 1}`, onclick: () => edit((l) => l.splice(j, 1)) }, icon('x'))),
      whenFields(s.when, `Status light ${j + 1}`, `status${j}:when`, (w, structural, tag) => at((o) => { o.when = w; }, structural, tag)),
      field('Lights', h('select', { 'aria-label': `Status light ${j + 1}: lights`, onchange: (e) => at((o) => setOrDel(o, 'lights', e.target.value === 'all' ? undefined : e.target.value)) },
        LIGHTS.map(([v, label]) => h('option', { value: v, selected: v === (s.lights || 'all') }, label)))),
      field('Effect', h('select', { 'aria-label': `Status light ${j + 1}: effect`, onchange: (e) => at((o) => setOrDel(o, 'effect', e.target.value === 'static' ? undefined : e.target.value)) },
        EFFECTS.map(([v, label]) => h('option', { value: v, selected: v === (s.effect || 'static') }, label)))),
      colorField({
        label: 'Color', value: s.color, inherit: '#FFFFFF', tag: `status${j}:color`,
        set: (v, structural, tag) => at((o) => setOrDel(o, 'color', v), structural, tag),
      }),
      field('Brightness', seg([['profile', 'As the profile'], ['fixed', 'Set'], ['volume', 'Volume'], ['mic', 'Mic level']], bmode,
        (m) => at((o) => setOrDel(o, 'brightness', m === 'profile' ? undefined : (m === 'fixed' ? 100 : m))))),
      bmode === 'fixed' ? levelField({ label: null, value: s.brightness, def: 100, clearable: false, tag: `status${j}:bright`, set: (v, st, tg) => at((o) => { o.brightness = v; }, st, tg) }) : null);
  });
  return section('Status lights', rows,
    h('button', { class: 'btn small', onclick: () => edit((l) => l.push({ when: 'mic_muted', lights: 'knobs', color: '#FF0000' })) }, 'Add a status light'),
    hint(list.length
      ? 'While one applies, its LEDs show it instead of the profile\u2019s lighting. For each module the first that applies wins, so put the most important first.'
      : 'LEDs can show what\u2019s going on: the knobs turn red while the mic is muted, say, or the base dims with the volume.'));
}

/** What's done with no key pressed, when something starts or ends. */
function automaticPanel() {
  const list = S.doc.automatic || [];
  const edit = (fn, structural = true, tag = null) => commit((d) => {
    d.automatic ||= [];
    fn(d.automatic);
    if (!d.automatic.length) delete d.automatic;
  }, { panel: structural, tag });
  const does = (j, part, caption) => actionEditor({
    caption, captionIcon: part === 'starts' ? 'play' : 'stop', itself: true, tag: `auto${j}:${part}`,
    get: () => S.doc.automatic?.[j]?.[part], set: (a, s, t) => edit((l) => setOrDel(l[j], part, a), s, t),
  });
  const cards = list.map((a, j) => section(WHEN.find(([v]) => v === whenKind(a.when))?.[1] || 'When',
    h('div', { class: 'row field' },
      h('div', { class: 'grow' }, h('select', { 'aria-label': `Automatic action ${j + 1}: when`, onchange: (e) => edit((l) => { l[j].when = newWhen(e.target.value); }) },
        WHEN.filter(([v]) => v !== 'always').map(([v, label]) => h('option', { value: v, selected: v === whenKind(a.when) }, label)))),
      h('button', { class: 'icon-btn', title: 'Remove', 'aria-label': `Remove automatic action ${j + 1}`, onclick: () => edit((l) => l.splice(j, 1)) }, icon('x'))),
    whenFields(a.when, `Automatic action ${j + 1}`, `auto${j}:when`, (w, structural, tag) => edit((l) => { l[j].when = w; }, structural, tag)),
    does(j, 'starts', 'When it starts'), does(j, 'ends', 'When it ends')));
  return [
    panelHead('Automatic', 'What MisterHUB does by itself, when something starts or ends'),
    section('With no key pressed',
      hint(list.length ? 'These go on in every profile, for as long as MisterHUB runs. They aren’t part of a profile, so sharing one never shares them.'
        : 'Turn the lights off when the PC is locked, start a macro when a call begins, or go to another profile in the evening. They go on in every profile, and sharing a profile never shares them.'),
      h('button', { class: 'btn small', onclick: () => edit((l) => l.push(l.some((a) => a.when === 'locked') ? { when: 'mic_in_use' } : { when: 'locked', starts: { lights: 'off' }, ends: { lights: 'on' } })) }, 'Add an automatic action')),
    cards,
  ];
}

/** Copies `text`, or selects it in `el` for Ctrl+C when the clipboard is out of reach. */
async function copyText(text, el) {
  try {
    await navigator.clipboard.writeText(text);
    toast('Copied.');
  } catch {
    const r = document.createRange();
    r.selectNodeContents(el);
    getSelection().removeAllRanges();
    getSelection().addRange(r);
    toast('Selected: press Ctrl+C to copy.');
  }
}

function codeBlock(label, text) {
  const pre = h('pre', { class: 'code' }, text);
  return field(label, pre, h('div', { class: 'row', style: { marginTop: '6px' } },
    h('button', { class: 'btn small', onclick: () => copyText(text, pre) }, 'Copy')));
}

function apiSection() {
  const api = S.doc.api || {};
  const on = api.enabled === true;
  const setApi = (fn) => commit((d) => { d.api ||= {}; fn(d.api); if (!Object.keys(d.api).length) delete d.api; }, { panel: true });
  const kids = [toggle('Let scripts and AI assistants control MisterHUB', on,
    (now) => setApi((a) => { if (now) a.enabled = true; else delete a.enabled; }))];
  if (!on) {
    kids.push(hint('Turn on to connect Claude or another AI assistant, or your own scripts. They can then switch profiles, press keys, run actions, show messages on keys and change these settings, as this window can.'));
    return section('Scripts and AI assistants', ...kids);
  }
  kids.push(field('Port', h('input', {
    type: 'number', min: 1024, max: 65535, value: api.port ?? '', placeholder: '4746', 'aria-label': 'Port',
    onchange: (e) => {
      const raw = e.target.value.trim();
      const n = Math.round(Number(raw));
      if (raw && (Number.isNaN(n) || n < 1024 || n > 65535)) { toast('Use 1024 to 65535.'); e.target.value = api.port ?? ''; return; }
      setApi((a) => setOrDel(a, 'port', raw ? n : undefined));
    },
  })));
  const q = (s) => `"${s}"`;
  const args = ['--mcp', ...(S.defaultConfig ? [] : ['--config', S.path])];
  kids.push(
    codeBlock('Claude Code: run once in a terminal', `claude mcp add --scope user misterhub -- ${q(S.exe)} ${args.map((a) => (a.startsWith('--') ? a : q(a))).join(' ')}`),
    codeBlock('Claude Desktop and others: add to the mcpServers in their config', JSON.stringify({ misterhub: { command: S.exe, args } }, null, 2)),
    hint('Only programs on this PC can connect, and only with the token in api.json beside the config file. An assistant can switch profiles, press keys, run any action, show messages on keys and change these settings. MisterHUB must be running for it to work.'),
  );
  return section('Scripts and AI assistants', ...kids);
}

function pluginsPanel() {
  const L = S.plugins;
  if (!S.catalogAsked) { S.catalogAsked = true; loadCatalog(); }
  const update = (uuid) => (S.catalog || []).find((e) => e.newer && e.uuid.toLowerCase() === uuid.toLowerCase());
  if (!L) { loadPlugins(); return [panelHead('Plugins', 'Stream Deck plugins'), hint('Looking for plugins…')]; }
  const used = (uuid) => {
    const names = new Set(L.plugins.find((p) => p.uuid === uuid)?.actions.map((a) => a.uuid));
    let n = 0;
    walk(S.doc.profiles, (o) => { if (o.plugin && names.has(o.plugin.action)) n++; });
    return n;
  };
  const add = async () => {
    try {
      const r = await MH.call('addPlugin');
      if (!r) return;
      toast(r.queued ? `Adding ${r.plugin.name} ${r.plugin.version}…` : `Added ${r.plugin.name} ${r.plugin.version}.`);
      loadPlugins();
    } catch (e) { toast(e.message); }
  };
  const remove = async (p) => {
    const n = used(p.uuid);
    const ok = await modal({
      title: `Remove ${p.name}?`,
      // Sentence by sentence, so each is translated whole.
      text: [n > 1 ? `${n} controls use its actions and will do nothing until it’s added again.` : n ? 'One control uses its actions and will do nothing until it’s added again.' : null,
        n ? ' ' : null, 'Its settings stay, in case you add it back.'],
      buttons: [{ label: 'Cancel', value: false }, { label: 'Remove', value: true, kind: 'primary' }],
    });
    if (!ok) return;
    try { await MH.call('removePlugin', { uuid: p.uuid }); toast(`Removing ${p.name}…`); loadPlugins(); } catch (e) { toast(e.message); }
  };
  const getNode = async (btn) => {
    const ok = await modal({
      title: 'Get Node.js?',
      text: 'Plugins written in JavaScript need Node.js. MisterHUB downloads the official Node.js 24 for Windows from nodejs.org (about 30 MB), checks it against the checksums the Node.js team signed, and keeps just node.exe in its own folder. Nothing is installed in Windows.',
      buttons: [{ label: 'Cancel', value: false }, { label: 'Download', value: true, kind: 'primary' }],
    });
    if (!ok) return;
    btn.disabled = true;
    btn.textContent = tr('Downloading…');
    try {
      const r = await MH.call('getNode');
      toast(`Node.js ${r.version} is ready.`);
    } catch (e) { toast(e.message); }
    loadPlugins();
  };
  /** The profiles that came with a plugin, which it may switch to. */
  const bundled = (p) => {
    if (!p.profiles?.length) return null;
    const here = (name) => S.doc.profiles.some((q) => q.name.toLowerCase() === name.toLowerCase());
    const missing = p.profiles.filter((name) => !here(name));
    return [hint(['It switches to profiles of its own: ', raw(p.profiles.join(', ')), '.']),
      missing.length ? h('button', { class: 'btn small', onclick: () => importProfiles('pluginProfiles', { uuid: p.uuid }) }, missing.length === 1 ? 'Add its profile' : 'Add its profiles') : null];
  };
  const kids = [panelHead('Plugins', 'Stream Deck plugins for keys, the dial and the knobs')];
  if (!L.service) kids.push(h('div', { class: 'notice first', role: 'status' }, 'MisterHUB isn’t running, so plugins don’t run either. They start with it.'));
  const nodeBtn = h('button', { class: 'btn small' }, 'Get Node.js');
  nodeBtn.onclick = () => getNode(nodeBtn);
  kids.push(section('Installed',
    h('div', { class: 'row' }, h('button', { class: 'btn small primary', onclick: browseCatalog }, 'Browse plugins…'), h('button', { class: 'btn small', onclick: add }, 'Add from a file…')),
    L.pending ? hint('Adding or removing… MisterHUB does it within a second or two.') : null,
    L.plugins.length ? h('div', { class: 'plugin-list' }, L.plugins.map((p) => h('div', { class: 'plugin' },
      p.icon ? h('img', { src: p.icon, alt: '' }) : h('div', { class: 'plugin-noicon' }),
      h('div', { class: 'grow' },
        h('div', { class: 'plugin-name' }, p.name, h('span', { class: 'plugin-ver' }, ` ${p.version}`)),
        h('div', { class: 'hint', style: { marginTop: 0 } }, p.author ? [raw(p.author), ' · '] : null,
          p.actions.length === 1 ? '1 action' : `${p.actions.length} actions`),
        h('div', { class: `plugin-state${p.problem ? ' bad' : ''}` }, p.problem ? p.problem : (p.running ? 'Running' : (L.service ? 'Starting…' : 'Not running'))),
        bundled(p)),
      update(p.uuid) ? h('button', { class: 'btn small primary', 'aria-label': `Update ${p.name}`, onclick: () => catalogPlugin(update(p.uuid)) }, 'Update…') : null,
      h('button', { class: 'btn small', 'aria-label': `Remove ${p.name}`, onclick: () => remove(p) }, 'Remove')))) : hint('None yet.'),
    L.broken.map((b) => hint(`${b.folder}: ${b.problem}`, true))));
  // Some to begin with, right here.
  const more = (S.catalog || []).filter((e) => e.installed == null);
  if (more.length) {
    kids.push(section('Free to add',
      h('div', { class: 'gallery-grid plugin-more' }, more.slice(0, PLUGINS_SHOWN).map((e) => h('button', { class: 'gallery-card', onclick: () => catalogPlugin(e) }, pluginCard(e)))),
      more.length > PLUGINS_SHOWN ? h('button', { class: 'btn small', onclick: browseCatalog }, `All ${S.catalog.length} plugins…`) : null));
  }
  if (L.needsNode || L.node) {
    kids.push(section('Node.js',
      L.node ? hint(`Node.js ${L.node.version} runs the plugins written in JavaScript (${L.node.path}).`)
        : [hint('Some of these plugins are written in JavaScript and need Node.js 20 or newer, which this PC doesn’t have.'), nodeBtn]));
  }
  kids.push(hint('Other plugins come as .streamDeckPlugin files from their makers’ sites or GitHub. Plugins are programs: add only ones you trust. Protected plugins from Elgato’s Marketplace only run in Elgato’s own app.'));
  return kids;
}

/** How many of the catalog's plugins the Plugins page shows by itself. */
const PLUGINS_SHOWN = 6;

/** What a card says of a plugin of the catalog. */
function pluginCard(e) {
  return [
    h('div', { class: 'card-title' }, e.icon ? h('span', { class: 'card-icon gallery-icon' }, iconEl(e.icon)) : letterTile(e.name, 'card-icon gallery-icon'), h('strong', null, raw(e.name)),
      e.installed == null ? null : h('span', { class: 'badge' }, e.newer ? 'Update' : 'Added')),
    h('p', null, e.about),
    h('p', { class: 'hint' }, [raw(e.author), ' · ', raw(e.license)]),
  ];
}

/** Pick a plugin from the catalog, then look it over before it's added. */
async function browseCatalog() {
  const list = await fetched('Plugins', 'Couldn’t open the plugin catalog', async () => {
    const got = await MH.call('catalogList');
    await iconList();
    return got;
  });
  if (!list) return;
  S.catalog = list;
  let q = '';
  await browse((place) => {
    const picked = modal({
      title: 'Plugins',
      wide: true,
      buttons: [{ label: 'Close', value: null }],
      body: (done) => {
        const box = h('div', { class: 'gallery-list' });
        const search = h('input', {
          type: 'search', class: 'lib-search', placeholder: `Search ${list.length} plugins`, 'aria-label': 'Search the plugins', value: q,
          oninput: (ev) => { q = ev.target.value; draw(); },
        });
        place.box = box;
        const card = (e) => galleryCard(place, e, done, pluginCard(e));
        const draw = () => {
          const words = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
          const hits = list.filter((e) => {
            const all = [e.name, e.author, e.needs, ...[e.about, e.group].flatMap((s) => [s, tr(s)])].join(' ').toLowerCase();
            return words.every((w) => all.includes(w));
          });
          const groups = [...new Set(hits.map((e) => e.group))];
          box.replaceChildren(...(hits.length ? groups.flatMap((g) => [g ? h('h3', { class: 'gallery-group' }, g) : '', h('div', { class: 'gallery-grid' }, hits.filter((e) => e.group === g).map(card))])
            : [h('div', { class: 'lib-none' }, list.length ? 'No plugin has that name.' : 'There are no plugins for this system yet.')]));
        };
        draw();
        return h('div', { class: 'gallery' },
          hint('Free Stream Deck plugins that were checked to run in MisterHUB. Each comes from its author’s own page on GitHub.'),
          h('div', { class: 'lib-find' }, icon('search'), search),
          box);
      },
    });
    keptPlace(place);
    return picked;
  }, catalogPlugin);
}

/** One plugin of the catalog: who made it, what it is, and Add. True once it's being added. */
async function catalogPlugin(e) {
  const mb = (e.size / 1e6).toFixed(e.size < 1e7 ? 1 : 0);
  const fresh = e.installed == null;
  const node = e.node && !S.plugins?.node;
  const line = (label, value) => h('div', { class: 'fact' }, h('span', null, label), value);
  const ok = await modal({
    title: fresh ? `Add ${e.name}?` : e.newer ? `Update ${e.name}?` : e.name,
    wide: true,
    buttons: fresh || e.newer ? [{ label: 'Cancel', value: false }, { label: fresh ? 'Add' : 'Update', value: true, kind: 'primary' }] : [{ label: 'Close', value: false }],
    body: () => [
      h('p', null, e.about),
      h('div', { class: 'facts' },
        line('Made by', h('span', null, raw(e.author))),
        line('Version', h('span', null, raw(fresh || !e.newer ? e.version : `${e.installed} → ${e.version}`))),
        line('License', h('span', null, raw(e.license))),
        line('Download', h('span', null, raw(`${mb} MB`))),
        e.needs ? line('For', h('span', null, raw(e.needs))) : null,
        line('From', h('button', { class: 'link', onclick: () => MH.call('catalogPage', { uuid: e.uuid }).catch((x) => toast(tr(x.message))) }, raw(e.page.replace('https://', '')))),
        line('Fingerprint', h('span', { class: 'mono sum' }, raw(e.sha256)))),
      e.needs ? hint(`It was checked to start and draw its keys, but not together with ${e.needs}.`) : null,
      node ? hint('It’s written in JavaScript and needs Node.js, which this PC doesn’t have. After adding it, press Get Node.js on the Plugins page.', true) : null,
      fresh || e.newer ? h('div', { class: 'notice' }, h('strong', null, 'A plugin is a program.'), ' ', 'It runs as you and can do whatever you can: read your files, use the network, start other programs. The fingerprint only proves that the file is the one that was checked, not that it’s safe. Add it if you trust its author.') : null,
    ],
  });
  if (!ok) return false;
  const r = await fetched(fresh ? `Adding ${e.name}` : `Updating ${e.name}`, `Couldn’t add ${e.name}`, () => MH.call('catalogAdd', { uuid: e.uuid, sha256: e.sha256 }),
    () => MH.call('catalogCancel').catch(() => {}));
  if (!r) return false;
  toast(r.queued ? `Adding ${e.name}…` : `Added ${e.name}.`);
  await loadPlugins();
  loadCatalog();
  return true;
}

/* ------------------------------------------------------------------ profiles */

function nameProblem(v, self) {
  if (!v) return 'A profile needs a name.';
  if (S.doc.profiles.some((p, i) => i !== self && p.name === v)) return `There is already a profile called “${v}”.`;
  return null;
}

/** Visit every action-like object under the profiles with its parent and key. */
function walk(o, fn, parent = null, key = null) {
  if (Array.isArray(o)) { o.forEach((x, i) => walk(x, fn, o, i)); return; }
  if (!o || typeof o !== 'object') return;
  fn(o, parent, key);
  for (const [k, v] of Object.entries(o)) walk(v, fn, o, k);
}

/** Build this profile on `name`, or (null) let it stand on its own, keeping all it shows now. */
function setBase(name) {
  const p = P();
  if ((p.base || null) === name) return;
  const was = p.base;
  const keep = name ? null : baked(p);
  commit((d) => {
    const q = d.profiles[S.p];
    if (keep) { Object.keys(q).forEach((k) => delete q[k]); Object.assign(q, keep); }
    else q.base = name;
  }, { panel: true });
  toast(name ? `“${p.name}” is now built on “${name}”.` : `“${p.name}” now has its own copy of what it took from “${was}”.`);
}

function renameProfile(from, to) {
  // Its page stays open, and the hub, which knows it by its old name, is asked for it again.
  if (S.pageOf?.[from]) S.pageOf[to] = S.pageOf[from];
  if (S.wantOnHub === from || S.onHub === from) S.wantOnHub = to;
  commit((d) => {
    d.profiles[S.p].name = to;
    if (d.profile === from) d.profile = to;
    for (const q of d.profiles) if (q.base === from) q.base = to;
    // Your saved actions too.
    walk([d.profiles, d.library?.actions, d.automatic], (o) => { if (o.profile === from && typeof o.profile === 'string') o.profile = to; });
  }, { panel: true });
}

function uniqueName(base) {
  let n = base;
  for (let i = 2; S.doc.profiles.some((p) => p.name === n); i++) n = `${base} ${i}`;
  return n;
}

async function newProfile(copy) {
  const name = await askText('New profile', 'Name', copy ? uniqueName(`${P().name} copy`) : uniqueName('Profile'));
  if (name === null) return;
  const v = name.trim();
  const problem = nameProblem(v, -1);
  if (problem) { toast(problem); return; }
  commit((d) => {
    // A copy doesn't take the apps: each app can follow only one profile.
    const made = copy ? { ...clone(d.profiles[S.p]), name: v } : { name: v, ...sameStyle() };
    delete made.apps;
    d.profiles.push(made);
    S.p = d.profiles.length - 1;
  }, { panel: true });
  renderAll();
  showPicked();
}
const duplicateProfile = () => newProfile(true);

/** A sound file's name as a key's label: “03_air-horn.mp3” is “Air horn”. */
function soundName(file) {
  const name = file.split(/[\\/]/).pop().replace(/\.[^.]+$/, '');
  const said = name.replace(/[_-]+/g, ' ').replace(/^\s*\d+[\s.)]+(?=\S)/, '').replace(/\s+/g, ' ').trim() || name;
  return said[0].toUpperCase() + said.slice(1);
}

/** A key's color on a soundboard: a run through the colors, over `n` keys. */
function boardColor(i, n) {
  const hue = 262 + (i / Math.max(n, 10)) * 250;
  const f = (k) => { const x = (k + hue / 30) % 12; return Math.round(255 * (0.42 - 0.27 * Math.max(-1, Math.min(x - 3, 9 - x, 1)))); };
  return `#${[f(0), f(8), f(4)].map((v) => v.toString(16).padStart(2, '0')).join('').toUpperCase()}`;
}

/** A key that plays `sound`, a file and the name on its key. */
const soundKey = (key, sound, color) => ({ key, color, icon: sound.icon || 'music', ...(sound.app_icon ? { app_icon: sound.app_icon } : {}), icon_color: '#FFFFFF', label: sound.name, action: { sound: sound.file } });

/** How many sounds a profile holds: eight to a page, with more than one page. */
const MAX_BOARD = 8 * MAX_PAGES;

/** Pages of keys for `sounds`: ten keys to a page, with one to stop the sounds on each, and one to
 * turn the page when there's more than one. */
function soundPages(sounds) {
  const many = sounds.length > 9;
  const per = many ? 8 : 9;
  const pages = [];
  for (let at = 0; at < sounds.length && pages.length < MAX_PAGES; at += per) {
    const some = sounds.slice(at, at + per);
    const keys = some.map((s, i) => soundKey(i, s, boardColor(at + i, sounds.length)));
    keys.push({ key: per, color: '#C62828', icon: 'stop', icon_color: '#FFFFFF', label: tr('Stop'), action: { sound: 'stop' } });
    if (many) keys.push({ key: 9, icon: 'tabler-filled:dots', icon_color: '#FFFFFF', label: tr('More'), action: { page: 'next' } });
    pages.push({ keys });
  }
  return pages;
}

/** The largest file that can be dropped on the window (LARGEST in settings/dropped.rs). */
const MAX_DROP = 20 * 1024 * 1024;
const SOUND_FILE = /\.(mp3|wav|m4a|aac|wma|flac|ogg|opus)$/i;
const PICTURE_FILE = /\.(png|jpe?g|gif)$/i;
const hasFiles = (e) => [...(e.dataTransfer?.types || [])].includes('Files');

/** The files in a drop, with those in the folders among them. Folders in those aren't looked at. */
async function droppedFiles(dt) {
  // Both have to be asked for before the drop is over.
  const entries = [...dt.items].map((i) => i.webkitGetAsEntry?.());
  const files = [...dt.files];
  const out = [];
  let folder = '';
  for (const [i, file] of files.entries()) {
    const dir = entries[i]?.isDirectory ? entries[i] : null;
    if (!dir) { out.push(file); continue; }
    folder ||= dir.name;
    const reader = dir.createReader();
    const inside = [];
    // It gives them a hundred at a time.
    for (;;) {
      const some = await new Promise((done) => { reader.readEntries(done, () => done([])); });
      if (!some.length) break;
      inside.push(...some.filter((x) => x.isFile && SOUND_FILE.test(x.name)));
    }
    inside.sort((a, b) => a.name.localeCompare(b.name));
    for (const x of inside) out.push(await new Promise((done) => { x.file(done, () => done(null)); }));
  }
  return { folder, files: out.filter(Boolean) };
}

/** Keep dropped sounds and pictures in MisterHUB's folder, as the page can't know where they are:
 * `kept` are the sounds, `pictures` the pictures, `why` is why any wasn't. */
async function keepFiles(files) {
  const kept = [];
  const pictures = [];
  let why = '';
  for (const f of files) {
    const picture = PICTURE_FILE.test(f.name);
    if (!picture && !SOUND_FILE.test(f.name)) { why = `“${f.name}” is neither a sound (MP3, WAV, M4A, AAC, WMA, FLAC, OGG, Opus) nor a picture (PNG, JPG, GIF).`; continue; }
    if (f.size > MAX_DROP) { why = `“${f.name}” is larger than 20 MB: choose it with a button instead.`; continue; }
    try {
      const data = await new Promise((done, failed) => {
        const r = new FileReader();
        r.onload = () => done(String(r.result).split(',')[1] || '');
        r.onerror = () => failed(new Error('it can’t be read'));
        r.readAsDataURL(f);
      });
      const got = await MH.call('keepFile', { name: f.name, data });
      (picture ? pictures : kept).push({ file: got.file, name: soundName(f.name), fresh: got.new });
    } catch (e) {
      why = `Couldn’t add “${f.name}”: ${e.message || e}`;
    }
  }
  return { kept, pictures, why };
}

/** Remove those of `kept` that were kept just now: nothing uses them after all. */
function forgetFiles(kept) {
  const files = kept.filter((x) => x.fresh).map((x) => x.file);
  if (files.length) MH.call('forgetFiles', { files }).catch(() => {});
}

/** Put dropped files on keys: a picture is the icon of key `at`, which it was dropped on. Sounds go
 * on that key and the empty ones after it; dropped on none, on the empty ones. */
async function dropFiles(dropped, at) {
  const [name, page] = [P().name, curPage()];
  const { files } = await dropped;
  const { kept, pictures, why } = await keepFiles(files);
  const p = S.doc.profiles.find((x) => x.name === name);
  if (!p) return;
  // On no key in particular, a picture has no use.
  const [logo, ...others] = at === null ? [null, ...pictures] : pictures;
  forgetFiles(others);
  if (logo && at !== null && !kept.length) {
    commit(() => {
      const k = keyEnsure(p, at, page);
      k.icon = PICTURE + logo.file;
      delete k.app_icon;
      if (k.display === 'label') delete k.display;
    }, { panel: true });
    if (P().name === name && curPage() === page) select({ t: 'key', i: at });
    toast(others.length ? 'A key shows one picture: the first is its icon now.' : `That picture is key ${at + 1}’s icon now.`);
    return;
  }
  if (!kept.length) { toast(why || (pictures.length ? 'Drop a picture on the key it’s for.' : 'There are no sounds in that.')); return; }
  if (logo && kept.length === 1) kept[0].icon = PICTURE + logo.file;
  else if (logo) forgetFiles([logo]);
  const start = at ?? 0;
  const free = Array.from({ length: 15 }, (_, n) => (start + n) % 15).filter((i) => i === at || !keyHas(keyOf(p, i, page)));
  const put = kept.slice(0, free.length);
  const left = kept.slice(free.length);
  forgetFiles(left);
  if (!put.length) { toast('Every key on this page is taken. Drop it on the key it should replace.'); return; }
  commit(() => {
    put.forEach((s, n) => putKey(p, free[n], soundKey(free[n], s, boardColor(free[n], 10)), page));
  }, { panel: true });
  if (P().name === name && curPage() === page) select({ t: 'key', i: free[0] });
  toast(left.length ? `This page had room for ${put.length} of ${kept.length} sounds.`
    : why || (put.length === 1 ? `“${put[0].name}” is on key ${free[0] + 1}.` : `${put.length} sounds are on their keys.`));
}

/** Make a soundboard: add sounds, listen to them, name and order them, and get a profile with a
 * key for each. */
async function soundboardMaker() {
  const sounds = [];
  const fresh = new Set();
  let busy = 0;
  let over = false;
  let on = null;
  let named = false;
  let boardIcon = 'music';
  await iconList();
  const base = S.doc.profiles.find((p) => p.name === 'Base') || await MH.call('baseProfile').catch(() => null);
  const newBase = base && !S.doc.profiles.some((p) => p.name === 'Base') ? base : null;
  const nameIn = h('input', { type: 'text', value: uniqueName(tr('My sounds')), 'aria-label': 'Name', oninput: () => { named = true; } });
  const list = h('div', { class: 'maker-list' });
  const said = h('p', { class: 'hint maker-said', role: 'status' });
  const keys = h('div', { class: 'maker-keys' });
  const listen = (file) => {
    on = file;
    MH.call('hearSound', { file }).catch(() => {});
    draw();
    if (!file) return;
    const look = async () => {
      if (on !== file || over) return;
      const got = await MH.call('heard', { file }).catch(() => null);
      if (on !== file || over) return;
      if (got?.wrong) said.textContent = tr(got.wrong);
      if (got?.on) { setTimeout(look, 300); return; }
      on = null;
      draw();
    };
    setTimeout(look, 600);
  };
  const move = (i, by) => { sounds.splice(i + by, 0, sounds.splice(i, 1)[0]); draw(); };
  let later = 0;
  const drawKeys = () => keys.replaceChildren(miniKeys({ keys: soundPages(sounds)[0]?.keys || [] }, base || undefined));
  const iconOf = (s) => (s.app_icon ? h('img', { class: 'app-thumb', src: appIconUrl(s.app_icon), alt: '' }) : iconEl(s.icon || 'music') || icon('image'));
  const row = (s, i) => h('div', {
    class: 'maker-row',
    // A picture dropped on a sound is that sound's icon.
    ondragover: (e) => { if (hasFiles(e)) e.currentTarget.classList.add('over'); },
    ondragleave: (e) => { if (!e.currentTarget.contains(e.relatedTarget)) e.currentTarget.classList.remove('over'); },
    'data-row': i,
  },
    h('button', { class: `btn small icon-btn${on === s.file ? ' on' : ''}`, 'aria-label': `Listen to “${s.name}”`, title: on === s.file ? 'Stop' : 'Listen', 'aria-pressed': String(on === s.file), onclick: () => listen(on === s.file ? null : s.file) }, icon(on === s.file ? 'stop' : 'play')),
    h('button', { class: 'btn small icon-btn own', 'aria-label': `Icon of “${s.name}”`, title: 'Icon', onclick: () => pickFor(s) }, iconOf(s)),
    h('input', {
      type: 'text', value: s.name, 'aria-label': `Name on key ${i + 1}`, spellcheck: 'false',
      oninput: (e) => { s.name = e.target.value; clearTimeout(later); later = setTimeout(drawKeys, 250); },
    }),
    h('button', { class: 'btn small icon-btn up', 'aria-label': `Move “${s.name}” up`, title: 'Move up', disabled: i === 0, onclick: () => move(i, -1) }, icon('chevron')),
    h('button', { class: 'btn small icon-btn', 'aria-label': `Move “${s.name}” down`, title: 'Move down', disabled: i === sounds.length - 1, onclick: () => move(i, 1) }, icon('chevron')),
    h('button', { class: 'btn small icon-btn', 'aria-label': `Remove “${s.name}”`, title: 'Remove', onclick: () => { sounds.splice(i, 1); if (on === s.file) listen(null); else draw(); } }, icon('x')));
  const draw = () => {
    if (over) return;
    keepFocus(list, () => list.replaceChildren(...(sounds.length ? sounds.map(row)
      : [h('div', { class: 'maker-none' }, h('strong', null, 'Drop sounds here'), h('span', null, 'MP3, WAV, M4A, AAC, WMA, FLAC, OGG or Opus, or a whole folder of them. A picture dropped on a sound is its icon.'))])));
    drawKeys();
    const make = $('#modal .btn.primary');
    if (make) make.disabled = !sounds.length || busy > 0;
  };
  /** What there is now, unless something went wrong. */
  const tell = (why) => {
    const pages = soundPages(sounds).length;
    said.textContent = tr(why || (busy ? 'Adding…' : sounds.length > MAX_BOARD ? `A profile holds ${MAX_BOARD} sounds: the ones after that are left out.`
      : pages > 1 ? `${sounds.length} sounds on ${pages} pages. Each page has a key that stops them.`
        : sounds.length ? 'One key stops them all. Pressing a key again stops its sound.' : ''));
  };
  /** Choosing an icon takes the window's place for a moment (see below). */
  let close = null;
  const pickFor = (s) => close({ s });
  const add = async (get, at = null) => {
    busy += 1;
    draw(); tell();
    let why = '';
    try {
      const got = await get();
      for (const s of got?.kept || []) if (s.fresh) fresh.add(s.file);
      const pictures = got?.pictures || [];
      for (const x of pictures) if (x.fresh) fresh.add(x.file);
      const [logo] = pictures;
      if (logo && at) { at.icon = PICTURE + logo.file; delete at.app_icon; } else if (logo) { boardIcon = PICTURE + logo.file; drawIcon(); }
      why = got?.why || (got && !got.kept.length && !logo ? 'There are no sounds in that.' : '');
      // The same sound twice would only be two keys that do the same.
      const more = (got?.kept || []).filter((s, i, all) => !sounds.some((x) => x.file === s.file) && all.findIndex((x) => x.file === s.file) === i);
      sounds.push(...more.map(({ file, name }) => ({ file, name })));
      if (got?.folder && !named && more.length) { nameIn.value = uniqueName(got.folder); named = true; }
    } catch (e) {
      why = tr(e.message || String(e));
    }
    busy -= 1;
    if (over) { tidy([]); return; }
    draw(); tell(why);
  };
  /** Files that were kept for this and aren't on it go again. */
  const tidy = (used) => {
    const files = [...fresh].filter((f) => !used.includes(f));
    fresh.clear();
    if (files.length) MH.call('forgetFiles', { files }).catch(() => {});
  };
  const from = (files) => files.map((file) => ({ file, name: soundName(file) }));
  const boardBtn = h('button', { class: 'icon-btn maker-icon', title: 'The soundboard’s icon', 'aria-label': 'The soundboard’s icon', onclick: () => pickFor(null) });
  const drawIcon = () => boardBtn.replaceChildren(iconEl(boardIcon) || icon('image'));
  let box = null;
  const show = () => modal({
    title: 'Make a soundboard',
    wide: true,
    buttons: [{ label: 'Cancel', value: null }, { label: 'Make soundboard', value: true, kind: 'primary' }],
    body: (done) => {
      close = done;
      box ||= h('div', {
        class: 'maker',
        ondragover: (e) => { if (hasFiles(e)) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; box.classList.add('over'); } },
        ondragleave: (e) => { if (!box.contains(e.relatedTarget)) box.classList.remove('over'); },
        ondrop: (e) => {
          box.classList.remove('over');
          if (!hasFiles(e)) return;
          e.preventDefault();
          const dropped = droppedFiles(e.dataTransfer);
          add(async () => { const { folder, files } = await dropped; return { folder, ...await keepFiles(files) }; }, sounds[e.target.closest('[data-row]')?.dataset.row] || null);
        },
      },
      h('div', { class: 'maker-side' },
        h('div', { class: 'field' }, h('label', null, 'Name'), h('div', { class: 'row' }, boardBtn, h('div', { class: 'grow' }, nameIn))),
        keys,
        h('div', { class: 'maker-add' },
          h('button', { class: 'btn', onclick: () => add(async () => { const files = await MH.call('pickSounds'); return files && { kept: from(files) }; }) }, icon('plus'), 'Add sounds…'),
          h('button', { class: 'btn', onclick: () => add(async () => { const got = await MH.call('soundsInFolder'); return got && { folder: got.name, kept: from(got.files) }; }) }, icon('plus'), 'Add a folder…'))),
      h('div', { class: 'maker-main' }, list, said));
      return box;
    },
  });
  drawIcon();
  let ok;
  for (;;) {
    const made = show();
    draw();
    $('#modal .maker-add .btn')?.focus();
    ok = await made;
    if (!ok?.s && ok?.s !== null) break;
    // Its icon, then back to where it was; unless something else took over meanwhile.
    const { s } = ok;
    const before = putAway;
    const v = await pickIcon(s ? s.icon : boardIcon, !!s);
    ok = null;
    if (dialog || putAway !== before) break;
    if (v?.startsWith('app:')) s.app_icon = v.slice(4);
    else if (v && s) { s.icon = v; delete s.app_icon; } else if (v) { boardIcon = v; drawIcon(); }
  }
  over = true;
  clearTimeout(later);
  MH.call('hearSound', { file: null }).catch(() => {});
  if (!ok || !sounds.length) { tidy([]); return; }
  const pages = soundPages(sounds);
  tidy([boardIcon, ...pages.flatMap((p) => p.keys.flatMap((k) => [k.action.sound, k.icon]))].map((x) => ownPicture(x) || x));
  commit((d) => {
    if (newBase) d.profiles.push(newBase);
    const board = { name: uniqueName(nameIn.value.trim() || tr('My sounds')), icon: boardIcon, base: 'Base', ...sameStyle() };
    if (pages.length > 1) board.pages = pages; else board.keys = pages[0].keys;
    d.profiles.push(board);
    S.p = d.profiles.length - 1;
  }, { panel: true });
  S.sel = { t: 'none' };
  renderAll();
  showPicked();
  toast(`Added “${P().name}”. Click a key to change its icon, color or volume.`);
}

/** A key as a small picture, with made-up readings. */
function miniKey(k, pad = {}) {
  const f = k && !k.show ? faceParts(k) : null;
  const shown = k?.plugin ? null : pic(null, () => keyAsk(k, pad, { css: 44, sample: true }));
  return h('div', {
    class: `key mini${f ? f.cls : ''}`,
    style: { backgroundColor: k?.color || pad.key_color || '#202124', color: k?.text_color || pad.text_color || '#fff' },
  }, f ? f.kids : k?.show ? h('span', { class: 'label live' }, SHOW_SHORT[k.show] || k.show) : null, shown);
}

/** The first page of a profile's keys as small pictures; keys it leaves empty come from `base`. */
function miniKeys(profile, base) {
  return h('div', { class: 'mini-keys' }, Array.from({ length: 15 }, (_, i) => {
    const k = (profile.keys || profile.pages?.[0]?.keys || []).find((x) => x.key === i) || (base?.keys || base?.pages?.[0]?.keys || []).find((x) => x.key === i);
    return miniKey(k, { ...sameStyle().keypad, ...base?.keypad, ...profile.keypad });
  }));
}

/** Add a gallery profile, with the profiles it's built on (nearest first) that
 * aren't here yet, and pick it. They take the style of the profile on show. */
function addWithBases(profile, bases) {
  const taken = new Set(S.doc.profiles.flatMap((p) => (p.apps || []).map((a) => a.toLowerCase())));
  const have = (name) => S.doc.profiles.some((p) => p.name === name);
  const bring = bases.filter((b) => !have(b.name));
  const { keypad: style } = sameStyle();
  const styled = (p) => (style ? { ...clone(p), keypad: { ...style, ...p.keypad } } : clone(p));
  commit((d) => {
    const made = styled(profile);
    made.name = uniqueName(made.name);
    // Each app can follow only one profile: leave out the ones another already follows.
    if (made.apps) {
      made.apps = made.apps.filter((a) => !taken.has(String(a).toLowerCase()));
      if (!made.apps.length) delete made.apps;
    }
    // Bring the profiles it's built on, unless there's one by that name already.
    for (const b of [...bring].reverse()) d.profiles.push(styled(b));
    if (made.base && !have(made.base) && !bases.some((b) => b.name === made.base)) delete made.base;
    d.profiles.push(made);
    S.p = d.profiles.length - 1;
  }, { panel: true });
  S.sel = { t: 'none' };
  renderAll();
  showPicked();
  toast(bring.length
    ? `Added “${P().name}”, and ${bring.map((b) => `“${b.name}”`).join(', ')} with the keys it shares. Change any key by clicking it.`
    : `Added “${P().name}”. Change any key by clicking it.`);
}

/* ------------------------------------------------------------------ the gallery */

/** Profiles others shared, in the gallery on GitHub: pick one, see what it does, add it. Apps
 * and games are listed apart; `kind` picks which shows first. Beside them are their groups, and on
 * top the suggested ones: for what's installed here, and what needs no app. A search looks in
 * both halves, the best match first. */
async function browseGallery(kind = 'app') {
  const list = await fetched('Profile gallery', 'Couldn’t open the gallery', async () => {
    const got = await MH.call('galleryList');
    await iconList();
    // The installed apps first, so each card shows its app's own icon from the start.
    if (!Array.isArray(S.apps)) {
      await MH.call('installedApps').then((l) => { if (Array.isArray(l)) S.apps = l; }).catch(() => {});
    }
    return got;
  });
  if (!list) return;
  loadApps();
  const groups = [...new Set(list.map((e) => e.group || 'More'))];
  // A gallery from before apps and games were apart lists everything as an app.
  const kindOf = (e) => (e.kind === 'game' ? 'game' : 'app');
  const count = (k) => list.filter((e) => kindOf(e) === k).length;
  const byTitle = (a, b) => a.title.localeCompare(b.title, undefined, { numeric: true });
  const here = list.filter(entryApp).sort(byTitle);
  const SUGGESTED = ' suggested';
  const start = () => (here.some((e) => kindOf(e) === kind) ? SUGGESTED : '');
  const inGroup = (l, g) => l.filter((e) => (e.group || 'More') === g);
  /** How well `e` answers a search, 0 the best, or -1 when a word isn't there at all. */
  const answers = (e, words) => {
    const title = e.title.toLowerCase();
    const said = words.join(' ');
    const fields = [title, (e.apps || []).join(' ').toLowerCase(), e.about.toLowerCase(), (e.group || '').toLowerCase()];
    if (title === said) return 0;
    if (` ${title}`.includes(` ${said}`)) return 1;
    const upTo = fields.findIndex((_, i) => words.every((w) => fields.slice(0, i + 1).some((f) => f.includes(w))));
    return upTo < 0 ? -1 : upTo + 2;
  };
  let q = '';
  let group = start();
  await browse((place) => {
    const picked = modal({
      title: 'Profile gallery',
      wide: true,
      buttons: [{ label: 'Close', value: null }],
      body: (done) => {
        const box = h('div', { class: 'gallery-list' });
        const tabs = h('div', { class: 'seg gallery-tabs', role: 'tablist' });
        const side = h('div', { class: 'gallery-side', role: 'tablist', 'aria-orientation': 'vertical', 'aria-label': 'Groups' });
        const search = h('input', {
          type: 'search', class: 'lib-search', 'aria-label': 'Search the gallery', value: q,
          oninput: (ev) => { q = ev.target.value; box.scrollTop = 0; draw(); },
        });
        place.box = box;
        const have = new Set(S.doc.profiles.map((p) => p.name));
        const card = (e) => galleryCard(place, e, done,
          h('div', { class: 'card-title' }, entryIcon(e), h('strong', null, e.title),
            have.has(e.name) ? h('span', { class: 'badge', title: 'You have a profile with this name' }, 'Added') : e.tested ? h('span', { class: 'badge', title: 'Somebody has tried it with the app' }, 'Tested') : null),
          h('p', { title: e.about }, e.about));
        const draw = () => {
          keepFocus(tabs, () => tabs.replaceChildren(...[['app', 'Apps'], ['game', 'Games']].map(([k, label]) => h('button', {
            class: k === kind ? 'on' : '', role: 'tab', 'aria-selected': String(k === kind),
            onclick: () => { if (k !== kind) { kind = k; group = start(); box.scrollTop = 0; draw(); } },
          }, label, ' ', h('span', { class: 'n' }, count(k))))));
          oneStop(tabs);
          search.placeholder = tr(`Search ${list.length} profiles`);
          const words = q.toLowerCase().split(/\s+/).filter(Boolean);
          const ours = list.filter((e) => kindOf(e) === kind).sort(byTitle);
          const mine = here.filter((e) => kindOf(e) === kind);
          // What needs no app: it has no logo of one. Every game's profile needs a game.
          const first = groups.find((g) => inGroup(ours, g).length);
          const rest = inGroup(ours, first).filter((e) => !mine.includes(e) && (kind === 'game' || !e.logo));
          const at = words.length ? null : group;
          keepFocus(side, () => side.replaceChildren(...[
            [SUGGESTED, 'Suggested', mine.length && mine.length + rest.length], ['', 'All', ours.length],
            ...groups.map((g) => [g, g, inGroup(ours, g).length]),
          ].filter(([, , n]) => n).map(([g, label, n]) => h('button', {
            class: g === at ? 'on' : '', role: 'tab', 'aria-selected': String(g === at),
            onclick: () => { group = g; q = ''; search.value = ''; box.scrollTop = 0; draw(); },
          }, label, h('span', { class: 'n' }, n)))));
          oneStop(side);
          const found = (k) => list.map((e) => [answers(e, words), e]).filter(([n, e]) => n >= 0 && kindOf(e) === k)
            .sort(([a, x], [b, y]) => a - b || byTitle(x, y)).map(([, e]) => e);
          const shown = words.length ? (kind === 'game' ? ['game', 'app'] : ['app', 'game']).map((k) => [k === 'game' ? 'Games' : 'Apps', found(k)])
            : at === SUGGESTED ? [['On this PC', mine], [first, rest]]
              : (at ? [at] : groups).map((g) => [g, inGroup(ours, g)]);
          const parts = shown.filter(([, these]) => these.length).flatMap(([g, these]) => [
            h('h3', { class: 'gallery-group' }, g, h('span', { class: 'n' }, these.length),
              g === 'Soundboards' ? h('button', { class: 'btn small', onclick: () => { done(null); soundboardMaker(); } }, 'Make your own…') : null),
            h('div', { class: 'gallery-grid' }, these.map(card))]);
          box.replaceChildren(...(parts.length ? parts : [h('div', { class: 'lib-none' }, words.length ? 'No profile has that name.' : 'The gallery is empty for now.')]));
        };
        draw();
        return h('div', { class: 'gallery' },
          h('div', { class: 'gallery-head' }, tabs, h('div', { class: 'lib-find' }, icon('search'), search)),
          h('div', { class: 'gallery-body' }, side, box));
      },
    });
    keptPlace(place);
    return picked;
  }, galleryProfile);
}

/** One gallery profile: its keys, what it does besides pressing keys, and Add. True once added. */
async function galleryProfile(entry) {
  const got = await fetched(`Add “${entry.title}”?`, `Couldn’t get “${entry.title}”`, () => MH.call('galleryGet', { id: entry.id }));
  if (!got) return false;
  // Built on Base: MisterHUB has that one built in.
  let bases = got.bases || [];
  const last = bases.length ? bases[bases.length - 1] : got.profile;
  if (last.base === 'Base' && !S.doc.profiles.some((p) => p.name === 'Base')) {
    const b = await MH.call('baseProfile').catch(() => null);
    if (b) bases = [...bases, b];
  }
  const danger = got.review.filter((r) => r.level === 'danger');
  const ok = await modal({
    title: `Add “${got.title}”?`,
    wide: true,
    body: () => h('div', { class: 'gallery-review' },
      h('div', { class: 'gallery-top' },
        miniKeys(got.profile, bases[0] || S.doc.profiles.find((p) => p.name === got.profile.base)),
        h('div', null,
          h('p', null, got.about),
          got.tested ? null : h('p', { class: 'hint' }, 'Nobody has tried this one with the app yet: its shortcuts come from the app’s own documentation.'),
          // A soundboard has none.
          got.source && !got.sounds ? h('p', { class: 'hint' }, `Shortcuts from ${got.source}.`) : null)),
      h('h3', null, 'What it does besides pressing keys'),
      got.review.length
        ? h('ul', { class: 'review' }, got.review.map((r) => h('li', { class: r.level }, r.level === 'danger' ? icon('warn') : null, h('span', null, r.text))))
        : h('p', { class: 'hint' }, 'Nothing: it presses keys, controls media and shows readings.'),
      danger.length ? h('p', { class: 'review-warn' }, `${danger.length === 1 ? 'One thing' : `${danger.length} things`} here could change your PC or run commands. Add it only if you trust whoever shared it.`) : null,
      got.notes?.length ? h('ul', { class: 'notes' }, got.notes.map((n) => h('li', null, n))) : null),
    buttons: [{ label: 'Cancel', value: false }, { label: danger.length ? 'Add anyway' : 'Add profile', value: true, kind: danger.length ? 'danger' : 'primary' }],
  });
  if (!ok) return false;
  // Its sounds first: without them its keys would do nothing.
  if (got.sounds && await fetched(`Add “${entry.title}”?`, 'Couldn’t get its sounds', () => MH.call('gallerySounds', { id: entry.id })) === null) return false;
  addWithBases(got.profile, bases);
  return true;
}

/** Short names for live readings on the small key pictures. */
const SHOW_SHORT = {
  clock: '12:00', volume: 'Vol', app_volume: 'App', mic: 'Mic', timer: 'Timer', weather: 'Sky',
  cpu_temp: 'CPU °', gpu_temp: 'GPU °', cpu: 'CPU', ram: 'RAM', gpu: 'GPU', now_playing: '♫', claude: 'Claude',
};

async function deleteProfile() {
  const p = P();
  const ok = await modal({
    title: `Delete “${p.name}”?`,
    text: 'Its keys, knobs and lighting go with it, and buttons that switch to it are cleared. Profiles built on it keep what they show. Undo (Ctrl+Z) brings it back while this window is open.',
    buttons: [{ label: 'Cancel', value: false }, { label: 'Delete', value: true, kind: 'danger' }],
  });
  if (!ok) return;
  // Profiles built on this one keep everything they show: it is written into them.
  const builtOn = S.doc.profiles.map((q, j) => (q.base === p.name ? [j, baked(q)] : null)).filter(Boolean);
  commit((d) => {
    for (const [j, b] of builtOn) d.profiles[j] = b;
    const name = d.profiles[S.p].name;
    const hadOne = new Set((d.library?.actions || []).filter((a) => JSON.stringify(a).includes(JSON.stringify({ profile: name }).slice(1, -1))));
    d.profiles.splice(S.p, 1);
    if (d.profile === name) delete d.profile;
    walk([d.profiles, d.library?.actions, d.automatic], (o, parent, key) => {
      if (o.profile === name && parent) {
        // A direction of a two-way turn goes with its turn.
        if (key === 'clockwise' || key === 'anticlockwise') o.__drop = true;
        else delete parent[key];
      }
    });
    walk([d.profiles, d.library?.actions], (o) => {
      if (o.turn && (o.turn.clockwise?.__drop || o.turn.anticlockwise?.__drop)) delete o.turn;
    });
    // A saved action that did nothing else goes with it.
    if (d.library?.actions) d.library.actions = d.library.actions.filter((a) => !hadOne.has(a) || ['action', 'press', 'turn', 'hold', 'double'].some((k) => a[k]));
    S.p = Math.max(0, S.p - 1);
  }, { panel: true });
  S.sel = { t: 'none' };
  renderAll();
  showPicked();
}

/**
 * Profiles from MasterHUB (.mhz files, or the ones it keeps on this PC), Stream Deck
 * (.streamDeckProfile files) or from .misterhub
 * files. MisterHUB names them so they don't clash, and says what it couldn't bring over.
 */
async function importProfiles(call, args = {}) {
  let r;
  try {
    r = await MH.call(call, { taken: S.doc.profiles.map((p) => p.name), ...args });
  } catch (e) {
    await modal({ title: 'Couldn’t import', text: String(e.message || e), buttons: [{ label: 'OK', value: null, kind: 'primary' }] });
    return;
  }
  if (!r) return;
  const added = r.profiles || [];
  // Its pictures go again if it isn't added, and only then do its plugins get their settings.
  const done = (keep) => MH.call('importDone', { keep, settings: keep ? r.pluginSettings || [] : [] });
  // A file can come from anyone: what could change the PC or run commands is shown first.
  const danger = (r.review || []).filter((x) => x.level === 'danger');
  if (added.length && r.review?.length) {
    const ok = await modal({
      title: 'What it does besides pressing keys',
      wide: true,
      body: () => h('div', { class: 'gallery-review' },
        h('ul', { class: 'review' }, r.review.map((x) => h('li', { class: x.level }, x.level === 'danger' ? icon('warn') : null, h('span', null, x.text)))),
        danger.length ? h('p', { class: 'review-warn' }, `${danger.length === 1 ? 'One thing' : `${danger.length} things`} here could change your PC or run commands. Add it only if you trust whoever shared it.`) : null),
      buttons: [{ label: 'Cancel', value: false }, { label: danger.length ? 'Add anyway' : 'Add profile', value: true, kind: danger.length ? 'danger' : 'primary' }],
    });
    if (!ok) { done(false).catch(() => {}); return; }
  }
  if (added.length) {
    try {
      await done(true);
    } catch (e) {
      await modal({ title: 'Couldn’t import', text: String(e.message || e), buttons: [{ label: 'OK', value: null, kind: 'primary' }] });
      return;
    }
    commit((d) => {
      d.profiles.push(...added);
      for (const q of added) if (q.base && !d.profiles.some((x) => x.name === q.base && x !== q)) delete q.base;
      S.p = d.profiles.length - added.length;
    }, { panel: true });
    S.sel = { t: 'none' };
    renderAll();
    showPicked();
  }
  const names = added.map((p) => `“${p.name}”`);
  let text = 'There were no profiles in it.';
  if (added.length === 1) text = r.notes?.length ? 'Some of it couldn’t come over:' : null;
  if (added.length > 1) text = `${names.join(', ')}. Pages and folders became profiles of their own, with keys that switch between them.${r.notes?.length ? ' Some of it couldn’t come over:' : ''}`;
  if (!added.length && r.notes?.length) text = null;
  await modal({
    title: added.length ? `Imported ${added.length === 1 ? names[0] : `${added.length} profiles`}` : 'Nothing imported',
    text,
    list: r.notes?.length ? r.notes : null,
    buttons: [{ label: 'OK', value: null, kind: 'primary' }],
  });
}

async function exportProfiles(profiles, name) {
  let r;
  try {
    r = await MH.call('exportProfiles', { profiles, name });
  } catch (e) {
    await modal({ title: 'Couldn’t export', text: String(e.message || e), buttons: [{ label: 'OK', value: null, kind: 'primary' }] });
    return;
  }
  if (!r) return;
  if (r.notes?.length) {
    await modal({ title: 'Exported', text: r.saved, list: r.notes, buttons: [{ label: 'OK', value: null, kind: 'primary' }] });
  } else toast(`Exported to ${r.saved.split('\\').pop()}.`);
}

/* ------------------------------------------------------------------ menus, dialogs */

let menuBack = null; // puts the keyboard back where it was before the menu
function showMenu(anchor, items) {
  const menu = $('#menu');
  if (menu.hidden) menuBack = focusBack();
  menu.replaceChildren(...items.map((it) => (it === '-' ? h('hr')
    : h('button', { role: 'menuitem', class: it[2] || '', onclick: () => { hideMenu(); it[1](); } },
      it[3] || null, it[4] || it[0].split('\t')[0], it[0].includes('\t') ? h('span', { class: 'shortcut' }, it[0].split('\t')[1]) : null))));
  menu.hidden = false;
  menu.scrollTop = 0;
  if (anchor.setAttribute) anchor.setAttribute('aria-expanded', 'true');
  // An element, or a point such as where the mouse was right-clicked.
  const r = anchor.getBoundingClientRect ? anchor.getBoundingClientRect() : anchor;
  const w = menu.offsetWidth;
  menu.style.left = `${Math.min(Math.max(8, r.left), window.innerWidth - w - 8)}px`;
  menu.style.top = `${Math.max(8, Math.min(r.bottom + 6, window.innerHeight - menu.offsetHeight - 8))}px`;
  menu.querySelector('button')?.focus();
}
function hideMenu(back = true) {
  if ($('#menu').hidden) return;
  $('#menu').hidden = true;
  document.querySelectorAll('[aria-expanded]').forEach((el) => el.removeAttribute('aria-expanded'));
  if (back) menuBack?.();
  menuBack = null;
}
document.addEventListener('mousedown', (e) => { if (!$('#menu').contains(e.target)) hideMenu(false); });

/** The dialog that's open: `close` puts it away as its first button would, and `must` says it's
 * a question about losing work, which has to be answered. */
let dialog = null;
/** How many dialogs were put away by something other than the person answering them. */
let putAway = 0;

function modal({ title, text, list, buttons, input, body, wide, must = false }) {
  // One at a time: the one before it is taken as given up on.
  dialog?.close();
  return new Promise((resolve) => {
    const back = $('#modal');
    let field = null;
    const refocus = focusBack();
    let open = true;
    const done = (v) => {
      if (!open) return;
      open = false;
      dialog = null;
      back.hidden = true;
      back.replaceChildren();
      document.removeEventListener('keydown', onKey, true);
      behind(false);
      refocus();
      resolve(v);
    };
    const onKey = (e) => {
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); done(buttons[0].value); }
      if (e.key === 'Enter' && field && e.target === field) { e.preventDefault(); e.stopPropagation(); done(field.value); }
    };
    dialog = { close: () => { putAway += 1; done(buttons[0].value); }, must };
    if (input) field = h('input', { type: 'text', value: input.value, 'aria-label': input.label });
    back.replaceChildren(h('div', { class: `modal${wide ? ' wide' : ''}`, role: 'dialog', 'aria-modal': 'true', 'aria-label': title },
      h('h2', null, title),
      text ? h('p', null, text) : null,
      body ? body(done) : null,
      list?.length ? h('ul', { class: 'notes' }, list.map((n) => h('li', null, n))) : null,
      field ? h('div', { class: 'field' }, h('label', null, input.label), field) : null,
      h('div', { class: 'buttons' }, buttons.map((b) => h('button', {
        class: `btn${b.kind ? ` ${b.kind}` : ''}`,
        onclick: () => done(b.value === '$input' ? field.value : b.value),
      }, b.label)))));
    back.hidden = false;
    behind(true);
    document.addEventListener('keydown', onKey, true);
    (field || back.querySelector('.btn.primary') || back.querySelector('.btn'))?.focus();
    field?.select();
  });
}

/** What `ask` gets, which may take a while: a dialog says so meanwhile. When it goes wrong it
 * says why and offers to try again. Null when the person gave up on it, or went on to something
 * else. */
async function fetched(title, failed, ask, giveUp = null) {
  for (;;) {
    const asked = ask().then((got) => ({ got }), (e) => ({ why: String(e.message || e) }));
    // What comes at once needs no dialog.
    let r = await Promise.race([asked, new Promise((go) => { setTimeout(go, 150); })]);
    if (!$('#modal').hidden) return null;
    if (!r) {
      let close;
      const left = modal({
        title, body: (done) => { close = done; return h('p', { class: 'loading', role: 'status' }, 'Loading…'); }, buttons: [{ label: 'Cancel', value: 'left' }],
      });
      r = await Promise.race([asked, left]);
      if (r === 'left') { giveUp?.(); return null; }
      close();
    }
    if (!r.why) return r.got;
    const again = await modal({ title: failed, text: r.why, buttons: [{ label: 'Close', value: false }, { label: 'Try again', value: true, kind: 'primary' }] });
    if (!again) return null;
  }
}

/** A card of a list `browse` shows, which remembers where the list was when it's picked. */
function galleryCard(place, e, done, ...kids) {
  const card = h('button', { class: 'gallery-card', onclick: () => { place.id = e; place.top = place.box.scrollTop; done(e); } }, kids);
  if (place.id === e) place.card = card;
  return card;
}

/** Pick something from a list of cards and look it over; anything but adding it leads back to the
 * list as it was. `show(place)` opens the list and gives what was picked, or null, and keeps in
 * `place` what `keptPlace` needs. `look` says true once it's settled. */
async function browse(show, look) {
  const place = {};
  for (;;) {
    const picked = await show(place);
    if (!picked) return;
    const before = putAway;
    // Something else took over meanwhile: the list doesn't come back over it.
    if (await look(picked) || dialog || putAway !== before) return;
  }
}

/** Put a list that's shown again where it was, with the keyboard on the card that was open. */
function keptPlace(place) {
  if (!place.card) return;
  place.box.scrollTop = place.top;
  place.card.focus({ preventScroll: true });
}

const askText = (title, label, value) => modal({
  title, input: { label, value },
  buttons: [{ label: 'Cancel', value: null }, { label: 'OK', value: '$input', kind: 'primary' }],
});

let toastTimer = 0;
/** How long a message stays: long enough to read, going by its length (Chinese and Japanese
 * say more in fewer characters). */
const readingTime = (text) => Math.min(12000, Math.max(3200, 1500 + 60 * [...text].reduce((n, c) => n + (c > '\u2e7f' ? 3 : 1), 0)));
function toast(text) {
  const t = $('#toast');
  t.textContent = tr(text);
  t.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.remove('show'), readingTime(t.textContent));
}

/** The base keeping the PC awake (the only thing the service warns about), with a way to stop
 * being told for a hub that stays on a stand. */
function tiltBanner(text) {
  setNotice('tilt', text, [{
    label: 'Don’t warn me again',
    onclick: () => {
      commit((d) => { d.tilt_warning = false; }, { panel: true });
      setNotice('tilt', null);
      toast('Turned off. Settings ▸ General ▸ Hub turns it back on.');
    },
  }]);
}

/* The banner has two uses: something wrong with the config, gone once that's saved, and notices,
   which stay until they're dismissed or no longer true. A problem comes first. */
const NOTICES = { tilt: null, update: null };
let bannerShows = null; // 'problem', or the notice's name

/** Set the notice called `name`, or take it away (null). */
function setNotice(name, text, actions = null) {
  NOTICES[name] = text ? { text, actions } : null;
  if (bannerShows === name) bannerShows = null;
  if (bannerShows !== 'problem') banner(null);
}

/** A message across the top: a warning (`info`) or an error. Its first sentence (or line) is
 * the headline; the rest says what to do. Without one, the banner goes back to a notice. */
function banner(text, kind = 'error', actions = null, name = 'problem') {
  const b = $('#banner');
  if (!text) {
    const next = Object.keys(NOTICES).find((k) => NOTICES[k]);
    if (!next) { bannerShows = null; b.hidden = true; }
    else if (bannerShows !== next) banner(NOTICES[next].text, 'info', NOTICES[next].actions, next);
    return;
  }
  bannerShows = name;
  b.setAttribute('role', kind === 'info' ? 'status' : 'alert');
  text = tr(text);
  b.className = `banner${kind === 'info' ? ' info' : ''}`;
  const m = /^(.+?[.:!?])(?:\s+|\n)([\s\S]+)$/.exec(text);
  const [lead, rest] = m && !m[1].includes('\n') ? [m[1], m[2]] : [text, null];
  b.replaceChildren(
    h('span', { class: 'banner-icon' }, icon(kind === 'info' ? 'warn' : 'error')),
    h('div', { class: 'msg' }, h('div', { class: 'text' }, h('b', null, lead), rest ? h('span', { class: 'rest' }, rest) : null)),
    ...(actions || []).map((a) => h('button', { class: 'btn small banner-btn', onclick: a.onclick }, a.label)),
    h('button', { class: 'icon-btn', title: 'Dismiss', 'aria-label': 'Dismiss', onclick: () => { if (name in NOTICES) NOTICES[name] = null; banner(null); } }, icon('x')));
  b.hidden = false;
}

/* ------------------------------------------------------------------ shortcut recording */

function startRecording(input, done) {
  stopRecording();
  readKeyboard();
  S.recording = { input, done, before: input.value };
  input.classList.add('recording');
  input.value = '';
  input.placeholder = tr('Press the keys… (Esc cancels)');
  input.focus();
  input.addEventListener('blur', () => stopRecording(), { once: true });
}
function stopRecording(combo = null) {
  const r = S.recording;
  if (!r) return;
  S.recording = null;
  r.input.classList.remove('recording');
  r.input.placeholder = 'ctrl+shift+m';
  if (combo) r.done(combo); else r.input.value = r.before;
}

/** Whether the Esc that stopped a recording is still down. Held, it repeats, and that's not for
 * the dialog behind to take as “close”. */
let escapeDown = false;
function leaveEscape() { escapeDown = true; }

// A drag is over by the next press, also one whose key went away with its page.
document.addEventListener('pointerdown', () => { S.drag = null; }, true);

for (const type of ['keydown', 'keyup', 'keypress']) {
  window.addEventListener(type, (e) => {
    if (escapeDown && type !== 'keypress') {
      if (e.key === 'Escape' && (e.repeat || type === 'keyup')) {
        if (type === 'keyup') escapeDown = false;
        e.preventDefault();
        e.stopImmediatePropagation();
        return;
      }
      escapeDown = false;
    }
    if (!S.macroRec) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    if (type !== 'keypress') S.macroRec.key(e);
  }, true);
}

window.addEventListener('keydown', (e) => {
  if (S.recording) {
    e.preventDefault();
    e.stopPropagation();
    if (['Control', 'Shift', 'Alt', 'AltGraph', 'Meta', 'OS'].includes(e.key)) return;
    const mods = Object.entries(modsOf(e)).filter(([, on]) => on).map(([m]) => m);
    if (e.key === 'Escape' && !mods.length) { leaveEscape(); stopRecording(); return; }
    const name = keyName(e);
    if (!name) return;
    stopRecording([...mods, name].join('+'));
    return;
  }
  // Find goes to the search there is: a dialog's, or the list's.
  if (e.ctrlKey && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'f' && !$('.tour')) {
    e.preventDefault();
    if ($('#modal').hidden && isSheet(S.sel)) { const at = $('#panel .set-find input'); at.focus(); at.select(); return; }
    if ($('#modal').hidden && S.side !== 'list') { S.side = 'list'; renderSide(); renderLibrary(); }
    const find = ($('#modal').hidden ? $('#library') : $('#modal')).querySelector('input[type=search]');
    if (find?.offsetParent) { find.focus(); find.select(); }
    return;
  }
  if (!$('#modal').hidden || $('.tour')) return;
  // Anything typed in, a search or a password too: Ctrl+Z there is about the typing.
  const inText = e.target.matches?.('textarea, input:not([type=range], [type=color], [type=checkbox], [type=radio])');
  const k = e.key.toLowerCase();
  if (e.ctrlKey && k === 's') { e.preventDefault(); save(); }
  else if (e.ctrlKey && !inText && (k === 'z' || k === 'y')) { e.preventDefault(); undo(k === 'z' && !e.shiftKey); }
  else if (e.key === 'Escape' && !$('#menu').hidden) hideMenu();
  else if (e.key === 'Tab' && !$('#menu').hidden) { e.preventDefault(); hideMenu(); }
  else if (e.key === 'Escape') {
    // Out of what's being typed first, then out of Settings or the selected control.
    if (inText) e.target.blur();
    else if (S.sel.t !== 'none' && S.drag === null && !S.dragAction) select({ t: 'none' });
  } else if (S.sel.t === 'key' && !inText && $('#menu').hidden) {
    const i = S.sel.i;
    if (e.ctrlKey && k === 'c') { e.preventDefault(); copyKey(i); }
    else if (e.ctrlKey && k === 'x') { e.preventDefault(); if (copyKey(i)) clearKey(i); }
    else if (e.ctrlKey && k === 'v') { e.preventDefault(); pasteKey(i, e.shiftKey); }
    else if (e.key === 'Delete' && keyHas(keyOf(P(), i))) { e.preventDefault(); clearKey(i); }
  }
}, true);

/* ------------------------------------------------------------------ load, save, close */

/** What's wrong in what one action, or part of one, says. */
function wrongIn(x) {
  const out = [];
  for (const k of ['keys', 'game_keys', 'hold_keys']) if (typeof x[k] === 'string' && x[k] && comboProblem(x[k])) out.push(comboProblem(x[k]));
  const named = Array.isArray(x.app_volume) || typeof x.app_volume !== 'object' ? x.app_volume : x.app_volume?.app;
  for (const app of listOf(named)) {
    if (typeof app === 'string' && !normalApp(app)) out.push(`“${app}” is not a program name; use one like spotify.`);
  }
  return out;
}

function problems() {
  const out = [];
  const names = new Set();
  S.doc.profiles.forEach((p, n) => {
    const on = (sel, page = null) => ({ p: n, page, sel });
    if (!p.name?.trim()) out.push({ text: tr('A profile has no name.'), at: on({ t: 'profile' }) });
    else if (names.has(p.name)) out.push({ text: tr(`Two profiles are called “${p.name}”.`), at: on({ t: 'profile' }) });
    names.add(p.name);
    /** Look through `o`, one key or control, called `what` and found at `at`. */
    const check = (o, what, at) => {
      const say = (text) => out.push({ text: `${[p.name, ...what].filter(Boolean).map((x) => tr(x)).join(', ')}: ${tr(text)}`, at });
      if (o?.turn && isSplit(o.turn) && !(o.menu?.length) && (!prune(o.turn.clockwise) || !prune(o.turn.anticlockwise))) {
        say('Set an action for both directions, or choose “Same both ways”.');
      }
      for (const j of o?.jobs || []) {
        if (j.turn && isSplit(j.turn) && (!prune(j.turn.clockwise) || !prune(j.turn.anticlockwise))) say('Set an action for both directions, or choose “Same both ways”.');
      }
      walk(o, (x) => wrongIn(x).forEach(say));
    };
    for (let page = 0; page < pageCount(p); page++) {
      for (const k of pageKeys(p, page) || []) {
        check(k, [pageCount(p) > 1 && `page ${page + 1}`, `key ${k.key + 1}`], on({ t: 'key', i: k.key }, page));
      }
    }
    if (p.dial) check(p.dial, ['dial'], on({ t: 'dial' }));
    for (const [k, v] of Object.entries(p.knobs || {})) check(v, [KNOBS[k] || k], on({ t: 'knob', pos: k }));
    for (const [k, v] of Object.entries(p.wheels || {})) check(v, [WHEELS[k] || k], on({ t: 'wheel', side: k }));
    for (const [k, v] of Object.entries(p.faders || {})) check(v?.sets, [faderTitle(k)], on({ t: 'fader', n: Number(k) }));
  });
  (S.doc.automatic || []).forEach((a) => {
    walk(a, (x) => {
      for (const text of wrongIn(x)) out.push({ text: `${tr('Automatic')}: ${tr(text)}`, at: { sel: { t: 'automatic' } } });
    });
  });
  if (S.doc.screensaver?.show === 'picture' && !S.doc.screensaver.image) out.push({ text: tr('Screensaver: choose a picture.'), at: { sel: { t: 'general' } } });
  return out;
}

/** Open the control a problem is about. */
function goToProblem(problem) {
  if (!problem) return;
  const { p, page, sel } = problem.at;
  if (p !== undefined) { S.p = p; S.hubProfile = null; }
  if (page != null) setCurPage(page);
  select(sel);
  renderAll();
  if (p !== undefined) showPicked();
}

/** Mark what stops the changes from being saved, on the picture of the hub. */
function markProblems() {
  if (!S.saveFailed) return;
  for (const { at } of problems()) {
    if (at.p !== S.p) continue;
    const { t, i, pos, side } = at.sel;
    if (t === 'key' && at.page !== curPage()) document.querySelectorAll('.page-tabs [role=tab]')[at.page]?.classList.add('wrong');
    else document.querySelector(t === 'key' ? `.board [data-key="${i}"]` : `.board [data-ctl="${t}${pos || side ? `:${pos || side}` : ''}"]`)?.classList.add('wrong');
  }
}

/** Save the config. `auto` is a save on its own after a change: it says so quietly. */
async function save(force = false, auto = false) {
  if (!S.doc) return false;
  clearTimeout(S.autoTimer);
  S.autoTimer = null;
  // What stops it is said across the top, and Save stays up to try again with.
  const notSaved = (why, actions = null) => { if (why) banner(why, 'error', actions); S.saveFailed = why ? tr(why) : true; renderTop(); return false; };
  const wrong = problems();
  if (wrong.length) {
    S.saveFailed = true;
    renderStage(); // marks them there
    return notSaved(`${tr('Not saved yet:')}\n${wrong.slice(0, 5).map((w) => w.text).join('\n')}`,
      [{ label: 'Show it', onclick: () => goToProblem(problems()[0]) }]);
  }
  const cfg = finalDoc();
  let r;
  try {
    r = await MH.call('save', { config: cfg, force });
  } catch (e) {
    return notSaved(`Not saved: ${e.message}`);
  }
  if (r.conflict) {
    const v = await modal({
      title: 'config.toml changed', must: true,
      text: 'The file was changed outside this window since it was opened.\nOverwrite it with your changes here, or reload it and lose them?',
      buttons: [{ label: 'Cancel', value: null }, { label: 'Reload from file', value: 'reload' }, { label: 'Overwrite', value: 'force', kind: 'primary' }],
    });
    if (v === 'force') return save(true, auto);
    if (v === 'reload') { await load(); return false; }
    return notSaved();
  }
  if (r.invalid) return notSaved(`Not saved: ${r.invalid}`);
  S.saveFailed = false;
  S.saved = JSON.stringify(cfg);
  S.savedNote = 'Saved';
  // A profile picked before it was saved can go on the hub now.
  if (S.wantOnHub && S.wantOnHub === P()?.name && S.wantOnHub !== S.onHub) showPicked();
  banner(null);
  if (!auto) toast('Saved. MisterHUB applies it in a moment.');
  if (!r.keptComments && !S.toldComments) {
    // Once a window is enough.
    S.toldComments = true;
    toast('Saved. (The comments in config.toml could not be kept this time.)');
  }
  renderTop();
  return true;
}

async function reloadFromFile() {
  if (dirty()) {
    const ok = await modal({
      title: 'Reload from file?', text: 'Your unsaved changes here will be lost.',
      buttons: [{ label: 'Cancel', value: false }, { label: 'Reload', value: true, kind: 'primary' }],
    });
    if (!ok) return;
  }
  await load();
}

async function requestClose() {
  try {
    await askToClose();
  } catch (e) {
    // Whatever went wrong in here, the window can be closed.
    console.warn(e);
    const v = await modal({
      title: 'Close without your last changes?', must: true, text: 'Your last changes aren’t saved.',
      buttons: [{ label: 'Keep editing', value: null, kind: 'primary' }, { label: 'Close without them', value: 'discard' }],
    });
    if (v === 'discard') MH.send('close');
  }
}

async function askToClose() {
  if (dialog?.must) { toast('Answer this first: it’s about changes that aren’t saved.'); return; }
  // Any other dialog goes with the window.
  dialog?.close();
  // A change still waiting to be saved on its own is saved now.
  if (dirty() && !problems().length && await save(false, true)) { MH.send('close'); return; }
  if (dialog) return;
  if (!dirty()) { MH.send('close'); return; }
  const v = await modal({
    title: 'Close without your last changes?', must: true,
    text: problems().length ? 'Some changes can’t be saved until what’s marked is fixed.' : S.saveFailed && S.saveFailed !== true ? S.saveFailed : 'Your last changes aren’t saved.',
    buttons: [{ label: 'Keep editing', value: null, kind: 'primary' }, { label: 'Close without them', value: 'discard' }],
  });
  if (v === 'discard') MH.send('close');
}

function renderAll() {
  renderTop();
  renderStage();
  renderPanel(true);
  renderLibrary();
}

function renderFatal(message) {
  document.body.classList.remove('sheet', 'lights');
  if (STAGE.parentElement !== $('.main')) $('.main').prepend(STAGE);
  $('#profiles').replaceChildren();
  $('#stage').replaceChildren(h('div', { class: 'fatal' },
    h('h2', null, 'config.toml can’t be read'),
    h('p', null, 'Fix it in Notepad, then try again. Nothing has been changed.'),
    h('pre', null, message),
    h('div', { class: 'row', style: { justifyContent: 'center' } },
      h('button', { class: 'btn', onclick: () => MH.call('openConfig') }, 'Open in Notepad'),
      h('button', { class: 'btn primary', onclick: () => load() }, 'Try again'))));
  $('#panel').replaceChildren();
  $('#side-tabs').replaceChildren();
  $('#library').replaceChildren();
}

async function load() {
  let r;
  try {
    r = await MH.call('load');
  autostart();
  MH.call('masterHubApp').then((v) => { S.masterHubApp = !!v; }).catch(() => {});
  // Not before its words are here: the window would show in English first.
  if (!S.icons) iconList().then(() => { if (S.doc && S.worded && !busy()) renderAll(); });
  } catch (e) {
    renderFatal(e.message);
    return;
  }
  S.path = r.path;
  S.version = r.version;
  S.donate = !!r.donate;
  S.os = r.os || 'windows';
  S.notices = !!r.notices;
  S.exe = r.exe || 'MisterHUB.exe';
  S.defaultConfig = r.defaultConfig !== false;
  S.systemLanguage = r.systemLanguage || 'en';
  S.languages = r.languages || [];
  /** The file can't be shown: nothing here may write over it. */
  const unreadable = async (why) => {
    S.doc = null;
    S.undo = [];
    S.redo = [];
    clearTimeout(S.autoTimer);
    S.autoTimer = null;
    await syncLanguage();
    renderFatal(why);
  };
  if (r.syntaxError) { await unreadable(r.syntaxError); return; }
  S.doc = r.config || {};
  try {
    if (S.doc.profiles !== undefined && !Array.isArray(S.doc.profiles)) throw new Error('profiles: [[profiles]]');
    if (!S.doc.profiles?.length) S.doc.profiles = [{ name: 'Default' }];
    S.saved = JSON.stringify(finalDoc());
  } catch (e) {
    // Read as TOML, but with a list where a table goes, or the like.
    await unreadable(r.problem || e.message);
    return;
  }
  // Before anything is said: the news at the top is written once.
  await syncLanguage();
  S.worded = true;
  S.savedNote = '';
  S.saveFailed = false;
  S.undo = [];
  S.redo = [];
  const want = r.startProfile ?? S.doc.profile;
  const i = S.doc.profiles.findIndex((p) => p.name === want);
  S.p = i >= 0 ? i : 0;
  if (['key', 'dial', 'knob', 'wheel', 'fader'].includes(S.sel.t) || isSheet(S.sel)) { /* keep */ } else S.sel = { t: 'none' };
  if (r.at) goBackTo(r.at);
  banner(r.problem ? `MisterHUB can’t use config.toml as it is:\n${r.problem}\nFix it here and save.` : null, 'info');
  // Something MisterHUB said about the hub before the page was there to hear it.
  S.update = r.update || null;
  S.portable = !!r.portable;
  updateBanner();
  MH.call('said').then((all) => {
    // Which profile the hub is on comes first: the rest is about it. It isn't gone to here.
    S.onHub ??= (all || []).find((m) => m.t === 'profile')?.name;
    for (const m of all || []) if (m.t !== 'profile') showInput(m);
  }).catch(() => {});
  MH.call('getLights').then((m) => { if (m && m !== S.lights) { S.lights = m; renderStage(); } }).catch(() => {});
  loadApps();
  try {
    renderAll();
  } catch (e) {
    if (!r.problem) throw e;
    await unreadable(r.problem);
  }
}

/** How many polls in a row a module may be missing before the board says it's gone: a busy
 * module sometimes doesn't answer one. */
const MISSES_BEFORE_GONE = 3;
async function pollDevices() {
  try {
    const found = await MH.call('devices');
    const id = (d) => `${d.kind}@${d.slot || d.serial}`;
    const here = new Set(found.map(id));
    S.misses ||= {};
    for (const k of Object.keys(S.misses)) if (here.has(k)) delete S.misses[k];
    // Keep a module that was here until it has missed a few polls.
    const held = (S.devices || []).filter((d) => !here.has(id(d)) && (S.misses[id(d)] = (S.misses[id(d)] || 0) + 1) < MISSES_BEFORE_GONE);
    for (const d of S.devices || []) if (!held.includes(d) && !here.has(id(d))) delete S.misses[id(d)];
    const list = [...found, ...held];
    if (JSON.stringify(list) !== JSON.stringify(S.devices)) {
      S.devices = list;
      renderStage();
    }
    const runs = await MH.call('masterHubRuns');
    if (runs !== S.masterHubRuns) {
      S.masterHubRuns = runs;
      setNotice('masterhub', runs ? 'MasterHUB is running. Cooler Master’s own app and MisterHUB can’t share the hub: quit MasterHUB from its icon near the clock, and turn it off under Startup apps in Task Manager.' : null);
    }
  } catch { /* try again next time */ }
}

/* ------------------------------------------------------------------ tour */

/** The first-run tour: where things are, one at a time. `at` finds what a step points to; a step
 * without it (or whose target isn't on the page) sits in the middle. */
const TOUR = [
  { title: 'Welcome to MisterHUB', text: 'A quick look around, in seven steps. Skip it if you like: it’s under Settings › About whenever you want it again.' },
  { at: () => $('#stage'), title: 'Your hub', text: 'This is your MasterHUB, as it’s set up now. Click a key, a knob, a scroll wheel or the dial to change what it does.' },
  { at: () => $('#side'), title: 'Actions and apps', text: 'Drag an action or an app onto a key, a knob or the dial. Search finds them by name; the pencil hides the ones you don’t use.' },
  { at: () => $('#side'), title: 'The selected control', text: 'Click a key, a knob or the dial and its settings open here, with the actions one tab away. Drag the edge to make this wider.' },
  { at: () => $('[data-foot="keypad"]') || $('[data-foot="dial"]'), title: 'Module settings', text: 'Each module has its own gear: the keypad’s holds the style of its keys, the dial’s its screen, the base’s how it sits. The bulbs set the lighting.' },
  { at: () => $('#profiles'), title: 'Profiles', text: 'A profile is a whole set of keys. One can take over by itself while its app is in front. Add brings in profiles from the gallery, for apps and for games.' },
  { at: () => $('#prefs'), title: 'Settings', text: 'Start-up, language, the screensaver, connections to other apps and more. Changes save themselves as you go; Ctrl+Z undoes them.' },
];

/** Show the tour from its first step. */
function startTour() {
  hideMenu();
  let i = 0;
  const back = h('div', { class: 'tour', role: 'dialog', 'aria-modal': 'true' });
  const hole = h('div', { class: 'tour-hole' });
  const bubble = h('div', { class: 'tour-bubble' });
  back.append(hole, bubble);
  const refocus = focusBack();
  const end = () => {
    back.remove();
    behind(false);
    refocus();
    window.removeEventListener('resize', place);
    document.removeEventListener('keydown', keys, true);
  };
  const go = (n) => { i = n; show(); };
  function place() {
    const target = TOUR[i].at?.();
    const r = target?.getBoundingClientRect();
    const seen = r && r.width && r.height;
    back.classList.toggle('middle', !seen);
    if (!seen) { hole.style.cssText = ''; bubble.style.cssText = ''; return; }
    const pad = 6;
    Object.assign(hole.style, { left: `${r.left - pad}px`, top: `${r.top - pad}px`, width: `${r.width + 2 * pad}px`, height: `${r.height + 2 * pad}px` });
    // Beside the target where there's room: below, above, left or right, else over it.
    const bw = bubble.offsetWidth, bh = bubble.offsetHeight, gap = 14;
    const W = window.innerWidth, H = window.innerHeight;
    const clampX = (x) => Math.max(12, Math.min(W - bw - 12, x));
    const clampY = (y) => Math.max(12, Math.min(H - bh - 12, y));
    let x, y;
    if (r.bottom + gap + bh < H) { x = clampX(r.left + r.width / 2 - bw / 2); y = r.bottom + pad + gap; }
    else if (r.top - gap - bh > 0) { x = clampX(r.left + r.width / 2 - bw / 2); y = r.top - pad - gap - bh; }
    else if (r.left - gap - bw > 0) { x = r.left - pad - gap - bw; y = clampY(r.top + r.height / 2 - bh / 2); }
    else if (r.right + gap + bw < W) { x = r.right + pad + gap; y = clampY(r.top + r.height / 2 - bh / 2); }
    else { x = clampX(r.left + r.width / 2 - bw / 2); y = clampY(r.top + r.height / 2 - bh / 2); }
    Object.assign(bubble.style, { left: `${x}px`, top: `${y}px` });
  }
  function show() {
    const s = TOUR[i];
    const last = i === TOUR.length - 1;
    back.setAttribute('aria-label', tr(s.title));
    bubble.replaceChildren(
      h('div', { class: 'tour-step' }, `${i + 1} of ${TOUR.length}`),
      h('h3', null, s.title),
      h('p', null, s.text),
      h('div', { class: 'tour-buttons' },
        last ? null : h('button', { class: 'btn small ghost', onclick: end }, 'Skip the tour'),
        h('span', { class: 'grow' }),
        i ? h('button', { class: 'btn small', onclick: () => go(i - 1) }, 'Back') : null,
        h('button', { class: 'btn small primary', onclick: () => (last ? end() : go(i + 1)) }, last ? 'Done' : 'Next')));
    place();
    bubble.querySelector('.primary').focus();
  }
  function keys(e) {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); end(); }
    else if (e.key === 'ArrowRight' && i < TOUR.length - 1) { e.preventDefault(); go(i + 1); }
    else if (e.key === 'ArrowLeft' && i > 0) { e.preventDefault(); go(i - 1); }
  }
  document.body.append(back);
  behind(true);
  window.addEventListener('resize', place);
  document.addEventListener('keydown', keys, true);
  show();
  // Seen once it's up: closing the window during it is a way of saying no, too.
  try { localStorage.setItem('mh.tour', 'seen'); } catch { /* no storage */ }
}

/** The tour, the first time the window opens with a config it can show. */
function firstTour() {
  let seen = true;
  try { seen = !!localStorage.getItem('mh.tour'); } catch { /* no storage: don't keep showing it */ }
  if (!seen && S.doc && $('#modal').hidden) setTimeout(startTour, 400);
}

/* ------------------------------------------------------------------ start */

$('#undo').append(icon('undo'));
$('#redo').append(icon('redo'));
$('#prefs').append(icon('gear'));
$('#prefs').addEventListener('click', () => select({ t: S.sel.t === 'general' ? 'none' : 'general' }));
{
  // What's beside the hub is as wide as it was last dragged to.
  const side = $('#side');
  const setSize = (px) => {
    document.body.style.setProperty('--side-w', `${Math.max(320, Math.min(window.innerWidth - 460, px))}px`);
    fitBoard();
  };
  try { const saved = Number(localStorage.getItem('mh.side')); if (saved) setSize(saved); } catch { /* no storage */ }
  const keep = () => { try { localStorage.setItem('mh.side', String(side.offsetWidth)); } catch { /* no storage */ } };
  $('#grip').addEventListener('keydown', (e) => {
    const by = { ArrowLeft: 24, ArrowRight: -24 }[e.key];
    if (!by) return;
    e.preventDefault();
    setSize(side.offsetWidth + by);
    keep();
  });
  $('#grip').addEventListener('mousedown', (e) => {
    e.preventDefault();
    const from = e.clientX + side.offsetWidth;
    const move = (ev) => setSize(from - ev.clientX);
    const up = () => {
      window.removeEventListener('mousemove', move);
      window.removeEventListener('mouseup', up);
      keep();
    };
    window.addEventListener('mousemove', move);
    window.addEventListener('mouseup', up);
  });
}
$('#undo').addEventListener('click', () => undo(true));
$('#redo').addEventListener('click', () => undo(false));
$('#save').addEventListener('click', () => save());
window.addEventListener('contextmenu', (e) => { if (!e.target.matches('input, textarea')) e.preventDefault(); });

load().then(() => {
  firstTour();
  pollDevices();
  loadPlugins();
  setInterval(pollDevices, 2500);
  // Plugins change only through this window (or the service, just after); look more often then.
  setInterval(() => { if (S.sel.t === 'plugins' || S.plugins?.pending) loadPlugins(); }, 1500);
});
