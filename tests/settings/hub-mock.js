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
  };
  window.__state = (change = {}) => { Object.assign(state, change); window.__ws.say(state); };
  window.WebSocket = class {
    constructor(url) { this.url = url; this.readyState = 0; window.__ws = this; setTimeout(() => { this.readyState = 1; this.say({ t: 'hello', nonce: 'n1' }); }, 5); }

    say(j) { this.onmessage?.({ data: j instanceof ArrayBuffer ? j : JSON.stringify(j) }); }

    send(text) {
      const j = JSON.parse(text);
      window.__sent.push(j);
      if (!j.proof) return;
      if (window.__refuse) { this.say({ t: 'no' }); this.close(); return; }
      this.say({ t: 'in', new: new URLSearchParams(location.search).has('new'), window: false });
      this.say(state);
    }

    close() { if (this.readyState === 3) return; this.readyState = 3; setTimeout(() => this.onclose?.(), 0); }
  };
})();
