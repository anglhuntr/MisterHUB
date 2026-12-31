'use strict';
// The hub on a screen: draws the pictures MisterHUB sends and sends back what's pressed and
// turned. What goes over the wire is described in server.rs.
(() => {
  const $ = (id) => document.getElementById(id);
  const make = (tag, cls, ...inside) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    e.append(...inside);
    return e;
  };

  // ---- Words: MisterHUB's language, whatever the phone's.

  let words = {};
  const say = (en, ...parts) =>
    parts.reduce((s, p, i) => s.replace(`{${i}}`, p), words[en] || en);
  const learn = () =>
    fetch('/words.json')
      .then((r) => r.json())
      .then((j) => {
        words = j.words;
        document.documentElement.lang = j.language;
      })
      .catch(() => {});

  /** What to call this device in Settings' list. */
  function device() {
    const ua = navigator.userAgent;
    if (/iPhone/.test(ua)) return 'iPhone';
    // An iPad says it's a Mac, but a Mac has no touch screen.
    if (/iPad/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)) return 'iPad';
    if (/Android/.test(ua)) return /Mobile/.test(ua) ? 'Android phone' : 'Android tablet';
    return /Windows/.test(ua) ? 'Windows PC' : /Macintosh/.test(ua) ? 'Mac' : 'Browser';
  }

  // ---- The connection.

  const store = {
    get: () => { try { return localStorage.getItem('key'); } catch { return null; } },
    set: (k) => { try { localStorage.setItem('key', k); } catch { /* private browsing */ } },
  };
  const isKey = (k) => /^[0-9a-f]{32}$/.test(k || '');
  // The link's key first, then the one this phone was last let in with.
  let keys = [location.hash.slice(1), store.get()].filter(isKey);
  let ws = null;
  let inside = false;
  let refused = false;
  /** This connection's: the numbers of both sides, and what seals and opens its messages. */
  let both = '';
  let toHub = null;
  let fromHub = null;
  let isWindow = false;
  let lostSince = 0;
  /** When the hub was last heard from. */
  let heardAt = 0;
  let retry = 0;

  const send = (j) => { if (inside && ws.readyState === 1) ws.send(toHub.seal(Seal.pack(j))); };
  const note = (text) => { if ($('note').textContent !== text) $('note').textContent = text; };
  const toWindow = (what) => { if (isWindow && window.ipc) window.ipc.postMessage(what); };

  function connect() {
    clearTimeout(retry);
    if (refused || (ws && ws.readyState < 2)) return;
    if (!keys.length) return noKey();
    toHub = fromHub = null;
    ws = new WebSocket(`ws://${location.host}/ws`);
    ws.binaryType = 'arraybuffer';
    const mine = ws;
    ws.onmessage = (e) => {
      if (ws !== mine) return;
      if (typeof e.data === 'string') return greeted(JSON.parse(e.data));
      const said = fromHub && fromHub.open(new Uint8Array(e.data));
      // Not from MisterHUB, or not as it sent it: start again.
      if (!said) return mine.close();
      heardAt = Date.now();
      // A picture starts with its place, which is never as high as a {.
      if (said[0] === 123) heard(JSON.parse(new TextDecoder().decode(said)));
      else picture(said);
    };
    ws.onclose = () => { if (ws === mine) closed(); };
  }

  function noKey() {
    // MisterHUB started again since: the window gets a new key from it.
    if (isWindow) return toWindow('lost');
    refused = true;
    $('hub').hidden = $('bar').hidden = true;
    note(say('This link no longer works. In MisterHUB’s Settings, under Phone & Screen, make a new one.'));
  }

  function closed() {
    inside = false;
    letGo();
    if (refused) return;
    lostSince ||= Date.now();
    const gone = Date.now() - lostSince;
    if (gone > 1500) {
      $('hub').classList.add('off');
      note(say('MisterHUB isn’t answering. Trying again…'));
    }
    // It may listen elsewhere now: the window can ask it.
    if (gone > 3000) toWindow('lost');
    // Nobody's looking, and browsers slow a hidden page down until it counts as gone: back when
    // it's on show again.
    if (document.hidden) return;
    retry = setTimeout(connect, gone > 20000 ? 3000 : 700);
  }

  /** What's said in the open, before both sides have keys: nothing else is believed unsealed. */
  function greeted(j) {
    if (j.t === 'hello' && !fromHub) {
      const mine = Seal.number();
      both = `${j.nonce} ${mine}`;
      const s = Seal.session(keys[0], both);
      toHub = Seal.way(s.from);
      fromHub = Seal.way(s.to);
      ws.send(JSON.stringify({ proof: Seal.proof(keys[0], both), nonce: mine, name: device() }));
    } else if (j.t === 'no' && !inside) {
      turnedAway();
    }
  }

  /** Keep this phone's key for next time. An iPhone or iPad opens a page on its home screen with
   * storage of its own, so there the key has to be in the address that's added; anywhere else it
   * stays out of it, and so out of the history and of a link that's passed on. */
  function keep() {
    store.set(keys[0]);
    const inAddress = /^iP/.test(device()) || store.get() !== keys[0];
    history.replaceState(null, '', inAddress ? `#${keys[0]}` : location.pathname);
  }

  function turnedAway() {
    inside = false;
    keys.shift();
    if (!keys.length) noKey();
  }

  function heard(j) {
    if (j.new) {
      // The link was good once: this phone has its own key from here on.
      keys = [Seal.ownKey(keys[0], both)];
    }
    if (j.t === 'in') {
      inside = true;
      isWindow = j.window;
      lostSince = 0;
      if (!isWindow) keep();
      note('');
    } else if (j.t === 'no') {
      turnedAway();
    } else if (j.t === 'full') {
      refused = true;
      if (j.new) keep();
      note(say('Too many screens are showing the hub. Close one of them, then reload this page.'));
    } else if (j.t === 'state') {
      show(j);
    } else if (j.t === 'sent') {
      send({ got: j.n });
    } else if (j.t === 'bye') {
      toWindow('close');
    }
  }
  // MisterHUB answers each of these. A connection that went dead, as when the computer drops off
  // the network, may look open for minutes: one that stays quiet is given up on.
  let askedAt = 0;
  setInterval(() => {
    const now = Date.now();
    // A page that was asleep asks first, before it judges.
    if (inside && now - askedAt < 3500 && now - heardAt > 6000) {
      const dead = ws;
      ws = null;
      dead.close();
      closed();
    }
    askedAt = now;
    send({ hi: 1 });
  }, 2000);
  const back = () => {
    if (document.hidden) return;
    if (!inside) lostSince = 0;
    connect();
  };
  document.addEventListener('visibilitychange', back);
  addEventListener('pageshow', back);
  // A new link opened over this page only changes what's after the #.
  addEventListener('hashchange', () => {
    const k = location.hash.slice(1);
    if (!isKey(k) || k === keys[0]) return;
    keys = [k, ...keys];
    refused = false;
    const old = ws;
    ws = null;
    if (old) old.close();
    inside = false;
    note(say('Connecting…'));
    connect();
  });

  // ---- Pictures: 0 to 14 the keys, 15 what's behind them, 16 the dial.

  const BEHIND = 15, DIAL = 16;
  const canvases = new Map();
  const newest = new Map();
  /** The last picture in each place, to turn when the hub is stood up. */
  const images = new Map();
  let tall = false;

  function picture(b) {
    const [place, kind] = b;
    const canvas = canvases.get(place);
    if (!canvas) return;
    const n = (newest.get(place) || 0) + 1;
    newest.set(place, n);
    if (kind === 2) {
      createImageBitmap(new Blob([b.subarray(2)], { type: 'image/jpeg' }))
        .then((img) => {
          if (newest.get(place) !== n) return img.close();
          images.get(place)?.close();
          images.set(place, img);
          paint(canvas, img);
        })
        .catch(() => {});
      return;
    }
    images.get(place)?.close();
    images.delete(place);
    canvas.width = canvas.height = 1;
    // Black behind the keys is no picture: the keypad's own face shows.
    if (kind === 1 && (place !== BEHIND || b[2] || b[3] || b[4])) {
      const c = canvas.getContext('2d');
      c.fillStyle = `rgb(${b[2]} ${b[3]} ${b[4]})`;
      c.fillRect(0, 0, 1, 1);
    }
  }

  /** Standing up, the hub is a quarter turn anticlockwise, and its pictures are made for that. */
  function paint(canvas, img) {
    const c = canvas.getContext('2d');
    canvas.width = tall ? img.height : img.width;
    canvas.height = tall ? img.width : img.height;
    if (tall) {
      c.translate(0, canvas.height);
      c.rotate(-Math.PI / 2);
    }
    c.drawImage(img, 0, 0);
  }

  function stand(up) {
    if (tall === up) return;
    tall = up;
    images.forEach((img, place) => paint(canvases.get(place), img));
  }

  // ---- Lights, as the hub's own are now.

  /** What's lit, by what of the hub it is, and what each shows. */
  const lights = new Map();
  function light(name) {
    const el = make('i', 'lit fx-off');
    lights.set(name, el);
    return el;
  }
  function shine(now) {
    if (!now) return;
    for (const [name, el] of lights) {
      const l = name.startsWith('fader:') ? now.faders[name.slice(6)] : now[name];
      const looks = JSON.stringify(l);
      if (!l || el.looks === looks) continue;
      el.looks = looks;
      el.className = `lit fx-${l.effect}`;
      el.style.setProperty('--L', l.color || '#fff');
      // Low levels look brighter than they measure.
      el.style.setProperty('--lvl', l.level ? 0.25 + 0.0075 * l.level : 0);
    }
  }

  // ---- Pressing and turning.

  /** What's held down here, by control, and how to let go of it. */
  const held = new Map();
  const buzz = () => { if (navigator.vibrate) navigator.vibrate(8); };
  function down(on, el) {
    if (held.has(on)) return;
    held.set(on, el);
    el.classList.add('down');
    buzz();
    send({ down: on });
  }
  function up(on) {
    const el = held.get(on);
    if (!el) return;
    held.delete(on);
    el.classList.remove('down');
    send({ up: on });
  }
  function letGo() { for (const on of [...held.keys()]) up(on); }
  addEventListener('blur', letGo);
  addEventListener('contextmenu', (e) => e.preventDefault());

  /** Enter and Space press `el`, as does a screen reader's tap. */
  function byKeyboard(el, on, extra = () => false) {
    el.addEventListener('keydown', (e) => {
      if (extra(e)) return e.preventDefault();
      if (e.key !== 'Enter' && e.key !== ' ') return;
      e.preventDefault();
      if (!e.repeat) down(on(), el);
    });
    el.addEventListener('keyup', (e) => {
      if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); up(on()); }
    });
    el.addEventListener('blur', () => up(on()));
    el.addEventListener('click', (e) => {
      if (e.detail === 0 && !held.has(on())) { down(on(), el); setTimeout(() => up(on()), 60); }
    });
  }

  function key(k) {
    const canvas = make('canvas');
    const el = make('button', 'key', canvas);
    el.type = 'button';
    canvases.set(k, canvas);
    const on = `key:${k}`;
    el.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      try { el.setPointerCapture(e.pointerId); } catch { /* already up */ }
      down(on, el);
    });
    for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) el.addEventListener(t, () => up(on));
    byKeyboard(el, () => on);
    return el;
  }

  const NOTCH = 15; // degrees
  const arrows = (turn) => (e) => {
    const by = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 }[e.key];
    if (by) turn(by);
    return !!by;
  };
  /** Turning the mouse wheel over `el`: `turn` gets whole notches. */
  function byWheel(el, turn) {
    let rolled = 0;
    el.addEventListener('wheel', (e) => {
      e.preventDefault();
      // A mouse sends about 100 a notch, a touchpad many small ones.
      rolled += e.deltaMode ? e.deltaY * 33 : e.deltaY;
      const by = Math.trunc(rolled / 90);
      if (by) { rolled -= by * 90; turn(by); }
    }, { passive: false });
  }
  const step = (d, label, act) => {
    const el = make('button', 'step');
    el.type = 'button';
    el.innerHTML = `<svg viewBox="0 0 12 12" aria-hidden="true"><path d="${d}"/></svg>`;
    el.setAttribute('aria-label', label);
    el.addEventListener('click', act);
    return el;
  };

  /**
   * A dial or knob. Dragging round it turns it; a tap in the middle presses it and staying
   * there holds it. The arrows beside it turn it a notch.
   */
  function round(on, what, title) {
    const mark = make('div', 'mark');
    const el = make('button', 'round');
    el.type = 'button';
    let angle = 0;
    const turn = (by) => {
      angle += by * NOTCH;
      mark.style.transform = `rotate(${angle}deg)`;
      buzz();
      send({ turn: on, by });
    };
    if (on !== 'dial') el.append(light(on));
    if (what.turn) el.append(mark);
    let drag = null;
    el.addEventListener('pointerdown', (e) => {
      if (e.button !== 0 || drag) return;
      try { el.setPointerCapture(e.pointerId); } catch { /* already up */ }
      const r = el.getBoundingClientRect();
      const [cx, cy] = [r.left + r.width / 2, r.top + r.height / 2];
      const away = Math.hypot(e.clientX - cx, e.clientY - cy) / (r.width / 2);
      drag = { id: e.pointerId, x: e.clientX, y: e.clientY, cx, cy, last: null, sum: 0, turned: !what.press || (what.turn && away > 0.78) };
      // A finger that stays put is a press being held; one that's about to turn it moves on.
      if (!drag.turned) drag.wait = setTimeout(() => down(on, el), what.turn ? 220 : 0);
    });
    el.addEventListener('pointermove', (e) => {
      if (!drag || e.pointerId !== drag.id || !what.turn || held.has(on)) return;
      const moved = Math.hypot(e.clientX - drag.x, e.clientY - drag.y);
      if (!drag.turned && moved < 10) return;
      drag.turned = true;
      clearTimeout(drag.wait);
      const [dx, dy] = [e.clientX - drag.cx, e.clientY - drag.cy];
      // Right at the middle, the least movement would spin it.
      if (Math.hypot(dx, dy) < 8) { drag.last = null; return; }
      const now = (Math.atan2(dy, dx) * 180) / Math.PI;
      if (drag.last !== null) {
        drag.sum += ((now - drag.last + 540) % 360) - 180;
        const by = Math.trunc(drag.sum / NOTCH);
        if (by) { drag.sum -= by * NOTCH; turn(by); }
      }
      drag.last = now;
    });
    const end = (e) => {
      if (!drag || e.pointerId !== drag.id) return;
      clearTimeout(drag.wait);
      const tap = e.type === 'pointerup' && !drag.turned && !held.has(on);
      drag = null;
      if (tap) { down(on, el); setTimeout(() => up(on), 40); } else up(on);
    };
    for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) el.addEventListener(t, end);
    byKeyboard(el, () => on, what.turn ? arrows(turn) : undefined);
    if (what.turn) byWheel(el, (by) => turn(-by));
    el.setAttribute('aria-label', what.name ? `${title}: ${what.name}` : title);
    const row = make('div', 'turner', el);
    if (what.turn) {
      row.prepend(step('M7.5 2.5 4 6l3.5 3.5', `${say('Turn left')}: ${what.name || title}`, () => turn(-1)));
      row.append(step('M4.5 2.5 8 6 4.5 9.5', `${say('Turn right')}: ${what.name || title}`, () => turn(1)));
    }
    return [row, el];
  }

  function wheel(side, what, title) {
    const on = `wheel:${side}`;
    const el = make('div', 'wheel');
    let rolled = 0;
    const turn = (by) => { buzz(); send({ turn: on, by }); };
    let drag = null;
    el.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      try { el.setPointerCapture(e.pointerId); } catch { /* already up */ }
      drag = { y: e.clientY, sum: 0 };
    });
    el.addEventListener('pointermove', (e) => {
      if (!drag) return;
      drag.sum += e.clientY - drag.y;
      rolled += e.clientY - drag.y;
      drag.y = e.clientY;
      el.style.setProperty('--roll', `${rolled}px`);
      const by = Math.trunc(drag.sum / 14);
      if (by) { drag.sum -= by * 14; turn(by); }
    });
    for (const t of ['pointerup', 'pointercancel', 'lostpointercapture']) el.addEventListener(t, () => { drag = null; });
    byWheel(el, turn);
    // Up is away from you, as on the hub's own wheel.
    const name = what.name || title;
    return make('div', 'turner',
      step('M2.5 7.5 6 4l3.5 3.5', `${say('Turn left')}: ${name}`, () => turn(-1)),
      el,
      step('M2.5 4.5 6 8l3.5-3.5', `${say('Turn right')}: ${name}`, () => turn(1)));
  }

  /** The sliders here, by number, to move as what they set changes. */
  const faders = new Map();
  function fader(f) {
    const name = f.name || say('Fader {0}', f.n);
    const input = make('input');
    Object.assign(input, { type: 'range', min: 0, max: 100, value: f.level ?? 50 });
    input.setAttribute('aria-label', name);
    const out = make('output', '', f.level ?? '–');
    const slot = make('span', 'slot', light(`fader:${f.n}`), input);
    const fill = () => slot.style.setProperty('--v', input.value);
    fill();
    let timer = 0, busy = 0;
    const go = () => { timer = 0; send({ fader: f.n, level: Number(input.value) }); };
    input.addEventListener('input', () => {
      busy = Date.now();
      out.textContent = input.value;
      fill();
      timer ||= setTimeout(go, 35);
    });
    faders.set(f.n, (level) => {
      if (level === null || Date.now() - busy < 800) return;
      input.value = level;
      out.textContent = level;
      fill();
    });
    return make('label', 'fader', make('span', 'name', name), slot, out);
  }

  // ---- Laying it out.

  let state = null;
  let built = '';

  function show(j) {
    const first = !state;
    const spoke = state && state.language;
    state = j;
    stand(j.vertical);
    if (spoke !== j.language) {
      learn().then(() => { built = ''; if (state) lay(state); });
      if (first) return;
    }
    lay(j);
  }

  function lay(j) {
    document.title = `${j.profile} · MisterHUB`;
    $('hub').hidden = $('bar').hidden = false;
    $('profile-name').textContent = j.profile;
    $('profile').setAttribute('aria-label', `${say('Profile')}: ${j.profile}`);
    $('pages').hidden = j.pages < 2;
    $('page').textContent = `${j.page + 1}/${j.pages}`;
    $('page').setAttribute('aria-label', say('Page {0} of {1}', j.page + 1, j.pages));
    $('before').disabled = j.page === 0;
    $('after').disabled = j.page + 1 >= j.pages;
    $('before').setAttribute('aria-label', say('Previous page'));
    $('after').setAttribute('aria-label', say('Next page'));

    $('pad').classList.toggle('tall', tall);
    pads.forEach((el, k) => {
      const [col, row] = [k % 5, Math.floor(k / 5)];
      el.style.gridArea = tall ? `${5 - col} / ${row + 1}` : `${row + 1} / ${col + 1}`;
      const b = j.keys[k];
      // A button that's off hears nothing more, not even the finger leaving.
      if (!b) up(`key:${k}`);
      el.disabled = !b;
      el.setAttribute('aria-label', b ? b.name || say('Key {0}', k + 1) : say('Empty key'));
    });

    // Rebuilding what's being dragged would drop it, so only when something about it changed.
    const parts = JSON.stringify([j.language, j.dial, j.knobs, j.wheels, j.faders.map((f) => [f.n, f.name])]);
    if (parts !== built) {
      built = parts;
      for (const on of [...held.keys()]) if (!on.startsWith('key:')) up(on);
      const d = j.dial;
      $('dial').hidden = !(d.turn || d.press || d.screen);
      const [row, face] = round('dial', d, say('Dial'));
      // The picture on it stays: it's sent only when it changes.
      face.prepend(canvases.get(DIAL));
      $('dial').replaceChildren(row);

      const named = (row, name) => {
        const el = make('div', 'knob', row);
        if (name) el.append(make('div', 'name', name));
        return el;
      };
      const titles = { left: say('Left knob'), middle: say('Middle knob'), right: say('Right knob') };
      const knobs = Object.keys(titles).filter((at) => j.knobs[at])
        .map((at) => named(round(`knob:${at}`, j.knobs[at], titles[at])[0], j.knobs[at].name));
      const sides = { left: say('Left wheel'), right: say('Right wheel') };
      const wheels = Object.keys(sides).filter((at) => j.wheels[at])
        .map((at) => named(wheel(at, j.wheels[at], sides[at]), j.wheels[at].name));
      $('knobs').replaceChildren(...knobs, ...wheels);
      $('knobs').hidden = !(knobs.length + wheels.length);
      faders.clear();
      $('faders').replaceChildren(...j.faders.map(fader));
      $('faders').hidden = !j.faders.length;
    }
    shine(j.lights);
    for (const f of j.faders) {
      const move = faders.get(f.n);
      if (typeof move === 'function') move(f.level);
    }

    $('hub').classList.toggle('off', j.asleep);
    // With the screens out on the hub, the page only goes dim: a phone's is lit anyway.
    $('hub').style.filter = j.dim === null || j.asleep ? '' : `brightness(${Math.max(j.dim, 20) / 100})`;
    if (inside) note(j.asleep ? say('The hub is dark while the computer sleeps or its monitors are off.') : '');
    if (!$('profiles').hidden) list();
    size();
  }

  /** As large as there's room for, with the keys square. */
  function size() {
    if (!state) return;
    const w = document.body.clientWidth - 24;
    const h = innerHeight - $('bar').offsetHeight - 20;
    const [cols, rows] = tall ? [3, 5] : [5, 3];
    const others = !$('dial').hidden || !$('knobs').hidden || !$('faders').hidden;
    // Side by side only where the keys stay large enough to hit.
    const wide = others && w > h * 1.05 && w > 278 + cols * 44;
    document.body.classList.toggle('wide', wide);
    const room = wide ? w - $('controls').offsetWidth - 14 : w;
    // Upright, the light around the keys fades out in 14 px over them.
    const tallest = wide ? h : (h - 14) * (others ? 0.62 : 1);
    // A key, with what's between and around them a twelfth of one.
    const across = (n) => n + (n + 1) / 12;
    const one = Math.floor(Math.max(36, Math.min(room / across(cols), tallest / across(rows), 180)));
    $('pad').style.setProperty('--gap', `${one / 12}px`);
    $('pad').style.width = `${one * across(cols)}px`;
    $('pad').style.height = `${one * across(rows)}px`;
    // Under the keys, the rest grows into the room that's left, as far as it all still fits.
    // Beside them, it shrinks a little rather than go on out of sight.
    const [most, least, at] = wide ? [1, 0.7, $('controls')] : [others ? 1.6 : 1, 1, $('hub')];
    for (let big = most; ; big -= 0.1) {
      document.body.style.setProperty('--big', Math.max(big, least).toFixed(1));
      if (big <= least + 0.01 || at.scrollHeight <= at.clientHeight) break;
    }
    beyond();
  }
  /** Which way the dial and knobs beside the keys go on. */
  function beyond() {
    const c = $('controls');
    c.classList.toggle('above', c.scrollTop > 2);
    c.classList.toggle('below', c.scrollTop + c.clientHeight < c.scrollHeight - 2);
  }
  $('controls').addEventListener('scroll', beyond);
  addEventListener('resize', size);

  // ---- Profiles and pages.

  function list(open = !$('profiles').hidden) {
    $('profiles').hidden = !open;
    $('profile').setAttribute('aria-expanded', open);
    if (!open) return;
    $('profiles').replaceChildren(...state.profiles.map((name) => {
      const b = make('button', '', name);
      b.type = 'button';
      if (name === state.profile) b.setAttribute('aria-current', 'true');
      b.addEventListener('click', () => { send({ profile: name }); list(false); $('profile').focus(); });
      return b;
    }));
  }
  $('profile').addEventListener('click', () => {
    list($('profiles').hidden);
    const now = $('profiles').querySelector('[aria-current]');
    if (now) now.focus();
  });
  addEventListener('pointerdown', (e) => { if (!e.target.closest('#profiles, #profile')) list(false); });
  addEventListener('keydown', (e) => { if (e.key === 'Escape' && !$('profiles').hidden) { list(false); $('profile').focus(); } });
  $('before').addEventListener('click', () => send({ page: state.page - 1 }));
  $('after').addEventListener('click', () => send({ page: state.page + 1 }));

  // ---- Off we go.

  $('glow').append(light('base'));
  canvases.set(BEHIND, $('behind'));
  canvases.set(DIAL, make('canvas'));
  const pads = Array.from({ length: 15 }, (_, k) => key(k));
  $('pad').append(...pads);
  learn().then(() => { if (!inside && !refused) note(say('Connecting…')); });
  connect();
})();
