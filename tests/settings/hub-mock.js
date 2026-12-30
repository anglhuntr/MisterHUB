// A made-up MisterHUB behind the page of the hub on screen: a WebSocket that answers what the
// page asks, and keeps what it sends in __sent.
(() => {
  window.__sent = [];
  window.__keys = window.__keys || [];
  window.__refuse = new URLSearchParams(location.search).has('refuse');
  const state = {
    t: 'state', language: 'en', profile: 'media', profiles: ['media', 'edit'], page: 0, pages: 2, vertical: false, asleep: false, dim: null,
    keys: Array.from({ length: 15 }, (_, k) => (k === 0 ? { name: 'Play' } : k === 3 ? { name: '' } : null)),
    dial: { name: 'Volume', turn: true, press: true, screen: true },
    knobs: { left: { name: 'Volume', turn: true, press: false }, middle: null, right: { name: '', turn: false, press: true } },
    wheels: { left: null, right: { name: 'Scroll' } },
    faders: [{ n: 1, name: 'Spotify', level: 40 }, { n: 3, name: '', level: null }],
    lights: {
      base: { effect: 'static', color: '#a855f7', level: 100 },
      'knob:left': { effect: 'static', color: '#a855f7', level: 100 }, 'knob:middle': { effect: 'off', color: null, level: 0 }, 'knob:right': { effect: 'wave', color: null, level: 60 },
      faders: { 1: { effect: 'static', color: '#22b8ff', level: 100 }, 3: { effect: 'rainbow', color: null, level: 100 } },
    },
  };
  window.__state = (change = {}) => { Object.assign(state, change); window.__ws.say(state); };
  window.WebSocket = class {
    constructor(url) { this.url = url; this.readyState = 0; window.__ws = this; setTimeout(() => { this.readyState = 1; this.open({ t: 'hello', nonce: 'n1' }); }, 5); }

    /** Said in the open. */
    open(j) { this.onmessage?.({ data: JSON.stringify(j) }); }

    /** Said sealed, as everything is once the page has proved who it is. */
    say(j) { this.raw(this.to.seal(j instanceof ArrayBuffer ? new Uint8Array(j) : new TextEncoder().encode(JSON.stringify(j)))); }

    raw(bytes) { this.onmessage?.({ data: bytes.slice().buffer }); }

    send(data) {
      if (typeof data !== 'string') {
        if (data.length % 64 !== 16) throw new Error('its length tells what it says');
        const said = this.from.open(data);
        if (!said) throw new Error('not sealed as it should be');
        const j = JSON.parse(new TextDecoder().decode(said));
        window.__sent.push(j);
        // It answers what only asks whether it is there.
        if (j.hi && !window.__deaf) this.say({ t: 'hi' });
        return;
      }
      const j = JSON.parse(data);
      window.__sent.push(j);
      if (!j.proof || this.to) throw new Error('said in the open');
      if (window.__refuse) { this.open({ t: 'no' }); this.close(); return; }
      const both = `n1 ${j.nonce}`;
      const key = [location.hash.slice(1), localStorage.getItem('key')].find((k) => k && Seal.proof(k, both) === j.proof);
      if (!key) throw new Error('no key of ours');
      const s = Seal.session(key, both);
      this.to = Seal.way(s.to);
      this.from = Seal.way(s.from);
      this.say({ t: 'in', new: new URLSearchParams(location.search).has('new'), window: false });
      this.say(state);
    }

    close() { if (this.readyState === 3) return; this.readyState = 3; setTimeout(() => this.onclose?.(), 0); }
  };
})();
