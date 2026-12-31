// A made-up MisterHUB behind the Settings page: answers what the page asks of the program.
(() => {
  const q = new URLSearchParams(location.search);
  if (q.has('slowwords')) {
    const real = window.fetch;
    window.fetch = async (...a) => { await new Promise((r) => { setTimeout(r, 600); }); return real(...a); };
  }
  if (!q.has('tour')) localStorage.setItem('mh.tour', 'seen');
  const config = {
    profile: 'media', ...(q.get('lang') ? { language: q.get('lang') } : {}), ...(q.get('turn') ? { orientation: q.get('turn') } : {}),
    lighting: { effect: 'static', color: '#1E88E5', brightness: 80 },
    profiles: [
      { name: 'media',
        keys: [
          { key: 0, label: 'Play\nPause', color: '#1E88E5', action: { media: 'play_pause' } },
          { key: 1, label: 'Prev', action: { media: 'previous' } }, { key: 2, label: 'Next', action: { media: 'next' } },
          { key: 3, show: 'cpu' }, { key: 4, label: 'Note\npad', color: '#2E7D32', action: { run: 'notepad.exe' } },
          { key: 5, show: 'clock' }, { key: 6, show: 'app_volume' }, { key: 7, show: 'now_playing' },
          { key: 14, label: 'Edit ›', color: '#6A1B9A', action: { profile: 'edit' } } ],
        dial: { screen: 'volume', turn: { volume: 2 }, press: { media: 'mute' } },
        knobs: { left: { turn: { volume: 2 } }, middle: { turn: { scroll: 3 } }, right: { label: 'Tabs', color: '#F59E0B', turn: { clockwise: { keys: 'ctrl+tab' }, anticlockwise: { keys: 'ctrl+shift+tab' } } } },
        wheels: { left: { turn: { volume: 2 } }, right: { turn: { scroll: 3 } } } },
      { name: 'edit', apps: ['code'], pages: [{ name: 'Tools', keys: [{ key: 0, label: 'Copy', action: { keys: 'ctrl+c' } }] }, { keys: [] }] },
      { name: 'A profile with a rather long name', base: 'media', keys: [] },
    ],
  };
  const mods = [['base', 'Base', '1'], ['keypad', '15-key LCD pad', '23'], ['dial', 'Dial', '134'], ['knobs', 'Knobs', '143'], ['roller', 'Scroll wheels', '33']];
  if (q.has('faders')) mods.splice(1, 4, ['sliders', 'Faders', '21'], ['dial', 'Dial', '134'], ['knobs', 'Knobs', '143']);
  const some = q.get('mods')?.split(',');
  const dot = 'data:image/gif;base64,R0lGODlhAQABAIAAAAUEBAAAACwAAAAAAQABAAACAkQBADs=';
  const answers = {
    // The hub's pictures: a dot for each, and what was asked for.
    pictures: (a) => { (window.__asked ||= []).push(...a.ask); return a.ask.map((k) => (k.key?.image === 'gone.png' ? null : [[dot, 0]])); },
    phones: () => ({ phones: window.__phones || [{ id: 'p1', name: 'iPhone', added: 1767000000, seen: 1767000000 }], addresses: ['192.168.1.20', '10.0.0.5'], listening: true, problem: null }),
    phoneInvite: (a) => ({ url: `http://${a.address}:4748/#0123456789abcdef0123456789abcdef`, size: 3, path: 'M0 0h1v1h-1zM2 1h1v1h-1z', seconds: 600 }),
    phoneRemove: (a) => { window.__phones = []; window.__removed = a.id; return null; },
    load: () => (window.__broken ? { path: 'C:\\config.toml', syntaxError: window.__broken } : { path: 'C:\\config.toml', config: JSON.parse(JSON.stringify(config)), version: '0.1.1', os: 'windows', notices: true, exe: 'MisterHUB.exe',
      systemLanguage: 'en', languages: [['es', 'Español'], ['fr', 'Français'], ['de', 'Deutsch'], ['ja', '日本語'], ['zh-Hans', '简体中文']],
      update: q.has('update') ? { version: '0.2.0' } : null, at: JSON.parse(q.get('at') || 'null') }),
    at: (a) => { (window.__at ||= []).push(a); return null; },
    save: (a) => { window.__saved = (window.__saved || 0) + 1; window.__config = a.config; if (window.__fail || q.get('save') === 'fail') throw new Error('Access is denied.'); return { saved: true, keptComments: true }; },
    said: () => [{ t: 'profile', name: 'media' }, { t: 'why', why: { because: window.__why || 'home', app: null } }, ...(q.has('tilt') ? [{ t: 'notice', text: "The hub's base keeps the PC awake. Standing at an angle, it sends a tilt report twice a second, and Windows counts each one as you using the PC, so the monitors won't turn off and it won't sleep. Lying flat, it stops. Nothing else can stop it, not even closing MisterHUB." }] : [])],
    pin: (a) => { setTimeout(() => window.MH.input({ t: 'why', why: { because: a.on ? 'pinned' : 'home', app: null } }), 5); return null; },
    getLights: () => 'on', devices: () => mods.filter(([k]) => !some || some.includes(k)).map(([kind, name, slot]) => ({ kind, name, slot, serial: `S${slot}` })),
    icons: () => ({ common: window.__common, version: '3.0', outline: null, filled: null }),
    installedApps: () => ['Blender', 'Discord', 'Firefox', 'GIMP', 'Notepad', 'OBS Studio', 'Spotify', 'Steam', 'Visual Studio Code'].map((name) => ({ name, id: name })),
    windows: () => [], plugins: () => ({ broken: [], service: true, pending: false, plugins: [{
      uuid: 'com.discord', folder: 'com.discord.sdPlugin', name: 'Discord', author: 'Claude', version: '1.0', running: true, problem: null, icon: null,
      profiles: ['Discord'], actions: [
        { uuid: 'com.discord.mute', name: 'OBS Studio', keys: true, dials: false, steps: true, states: ['Spotify', null], inspector: false },
        { uuid: 'com.discord.level', name: 'Spotify', keys: false, dials: true, steps: false, states: [null], inspector: false }] }] }),
    pluginProfiles: () => ({ notes: [], review: [], profiles: [{ name: 'Discord', keys: [{ key: 0, plugin: { action: 'com.discord.mute', id: 'd1' } }] }] }),
    copyPluginSettings: (a) => { (window.__copied ||= []).push(...a.pairs); return null; }, audioDevices: () => ['Headphones', 'Speakers'],
    catalogList: () => window.__catalog || ['de.example.home', 'com.discord'].map((uuid, i) => ({ uuid, name: ['Lights at Home', 'Discord'][i], author: 'Claude', about: '…', group: '…', icon: i ? null : 'home', version: '1.10', license: 'Claude', page: `https://github.com/a/${i}`, size: 1500000, sha256: 'ab'.repeat(32), node: !i, needs: i ? null : 'Home Assistant', installed: i ? '1.9' : null, newer: !!i })),
    catalogAdd: (a) => { window.__added = a; if (window.__refuse) throw new Error(window.__refuse); return { queued: false, plugin: {} }; },
    backups: () => [], timeZones: () => [{ key: 'Tokyo Standard Time', name: 'Tokyo' }], zoneTimes: () => ({}), masterHubApp: () => true, masterHubRuns: () => !!window.__masterhub, autostart: (a) => { if (a.on !== undefined) window.__autostart = a.on; return !!window.__autostart; },
    importProfiles: () => window.__import, importDone: (a) => { (window.__importDone ||= []).push(a); return null; }, temps: () => ({ cpu: 54, gpu: 48 }),
    streamlabsLists: () => ({ scenes: [{ name: 'Desk', items: ['Webcam'] }, { name: 'Gaming', items: ['Logo'] }], sounds: ['Mic/Aux'] }),
    twitchWho: () => null, discordWho: () => null, twitchSignIn: () => ({ code: 'ABCD-1', page: 'x' }), discordSignIn: () => 'kim',
    twitchWait: async () => { while (window.__wait) await new Promise((r) => setTimeout(r, 5)); return 'sam'; },
    discordSounds: () => { if (window.__noSounds) throw new Error('Unknown command'); return [{ id: '1', name: 'Spotify', server: '', server_name: '' }, { id: '77', name: 'Claude', server: '5', server_name: 'Friends' }]; },
    discordChannels: () => [{ id: '7', name: 'Lounge', server: 'Friends' }, { id: '8', name: 'Spotify', server: 'Friends' }],
    claude: () => window.__claude ||= { file: 'C:\\Users\\you\\.claude\\settings.json', found: true, connected: null, off: false, problem: null, adds: '{\n  "hooks": {}\n}' },
    claudeConnect: () => (window.__claude = { ...window.__claude, connected: true }), claudeDisconnect: () => (window.__claude = { ...window.__claude, connected: null }),
    obsTest: (a) => { window.__obsTest = a; throw new Error('OBS didn’t answer'); },
    secretHas: () => false, obsLists: () => ({ scenes: ['Desk', 'Gaming'], inputs: ['Mic/Aux', 'Webcam'], transitions: ['Cut', 'Fade'] }), obsInside: (a) => (a.scene ? ['Webcam', 'Logo'] : ['Blur']), pickSound: () => 'C:\\Sounds\\ding dong.mp3', pickSoundFolder: () => 'C:\\Sounds', audioDevices: (a) => (a.input ? [{ name: 'Microphone (USB)', default: true }] : [{ name: 'Speakers (Realtek)', default: true }, { name: 'CABLE Input (VB-Audio)', default: false }]),
    pickImage: () => 'C:\\Pictures\\logo.png', pickSounds: () => window.__picked ?? ['03_air-horn.mp3', 'C:\\Sounds\\drum roll.wav'], keepFile: ({ name, data }) => { (window.__kept ||= []).push([name, atob(data)]); return { file: `${/png$/.test(name) ? 'pictures' : 'sounds'}\\mine\\${name}`, new: name !== 'old.wav' }; }, forgetFiles: ({ files }) => { (window.__forgot ||= []).push(...files); return null; }, hearSound: ({ file }) => { window.__hears = file; return null; }, heard: () => ({ on: !!window.__long, wrong: window.__wrong || null }),
    soundsInFolder: () => (window.__sounds ?? { name: 'Party', files: ['01_air-horn.mp3', 'C:\\Sounds\\drum roll.wav'] }), midiOutputs: () => [], haEntities: () => [{ id: 'light.desk', name: 'Desk', value: '40%', level: 40, on: true }, { id: 'sensor.hall', name: 'Hall', value: '21.5°', level: null, on: false }], galleryLogo: ({ id }) => (window.__logos ||= []).push(id) && (id === 'a' ? 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==' : null), galleryList: () => [{ id: 'a', title: 'Inkscape', about: 'x', kind: 'app', logo: true }, { id: 'c', title: 'Krita', about: 'z', kind: 'app' }, { id: 'b', title: 'Doom', about: 'y', kind: 'game' }], updateCheck: () => { if (window.__offline) throw new Error('GitHub answered 503'); return { newer: window.__newer || null, latest: window.__newer?.version || S.version }; },
  };
  window.__calls = [];
  window.ipc = { postMessage(m) {
    const { id, cmd, args } = JSON.parse(m);
    window.__calls.push(cmd);
    if (cmd === 'theme') return void setTimeout(() => window.MH.reply(id, true, null));
    setTimeout(async () => { try { window.MH.reply(id, true, await (answers[cmd] || (() => null))(args)); } catch (e) { window.MH.reply(id, false, e.message); } }, 5);
  } };
})();
