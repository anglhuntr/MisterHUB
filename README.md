# MisterHUB

Open-source, native Rust control software for the Cooler Master MasterHUB modular control hub,
whose vendor software is no longer maintained. Not affiliated with or endorsed by Cooler Master.

This is an independent interoperability implementation written from the protocol notes in
[`docs/`](docs/protocol.md). It contains no vendor code or assets.

## Status

| Area | State |
|---|---|
| Module detection, hot-plug | done, tested on hardware |
| Input events | keys, dial, knobs, wheels tested on hardware; sliders untested (no module); the base's tilt sensor reports "flat" in every position |
| Host mode, key / screen images, key colour, backlight | tested on hardware, including from a fresh plug-in |
| Background service `misterhubd`: profiles, key labels, actions, live volume dial | tested on hardware |
| Base / knob LEDs: effect, colour, brightness, per-knob colour, per profile | tested on hardware; sliders untested (no module) |
| Tray icon, start with Windows, config reload | tested on hardware, including start at sign-in |
| Hub handed back to its firmware after a crash | tested on hardware |
| Hub goes dark when Windows sleeps, shuts down or signs out | built; not yet tested on hardware |
| Settings window: keys, knobs, dial, wheels, lighting, profiles | tested on hardware |
| Light theme for Settings (or dark, or like Windows) | built; not yet tested |
| Mic mute and level, switching audio devices, monitor and hub brightness | tested on hardware |
| Toggle keys, game hotkeys, seeking, album art | tested on hardware |
| Timer, weather, temperature and time-zone tiles; status lights | tested on hardware |
| Import from MasterHUB (`.mhz` and its own profiles), export, backups | tested on hardware |
| Key looks: icons (system and Tabler), label position and size, GIFs, looks that follow what's going on | tested on hardware |
| Ready-made profiles (media, video calls, gaming, desktop) | tested on hardware |
| Screensaver (dim, off, clock, picture) | tested on hardware |
| Stream Deck plugins: keys, dial, knobs, settings pages | tested on hardware with the test plugin and On Air Clock (Node.js) |
| Installer | not started |
| Firmware update | will not be implemented |

## Build

Needs Rust stable and the MSVC build tools (Windows).

```powershell
cargo build --release
```

If the checkout lives somewhere the MSVC linker can't write to (some sandboxed folders), point
the build output elsewhere in a local, untracked `.cargo/config.toml`:

```toml
[build]
target-dir = "C:/path/outside/the/sandbox"
```

## Running the service

Quit the vendor MasterHUB app first (including its tray icon), and turn off its entry in Task
Manager → Startup apps: it takes the screens back.

```powershell
misterhubd
```

`misterhubd` runs in the notification area. Left-click its icon to open the settings window.
The right-click menu shows how many modules are connected and has:

- **Settings…**: the settings window (below).
- **Profile**: switch profiles.
- **Follow the app in front**: turns app profiles (below) on or off. While one has taken over,
  the menu shows which program it is for.
- **Reload config** and **Edit config…** (opens the file in Notepad). Saved changes are also
  picked up on their own within a second; a config with errors is ignored and the old one kept,
  with the reason in the log.
- **Open log**: `%LOCALAPPDATA%\MisterHUB\misterhubd.log` (or `--log <file>`).
- **Start with Windows**: adds or removes `MisterHUB` under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, pointing at the exe it was ticked from.
- **Quit**: the screens go back to their stored logo and the LEDs to their own effect.

Without `--config` it reads `%APPDATA%\MisterHUB\config.toml`, and writes a starter copy of
[`examples/config.toml`](examples/config.toml) there on first run; that file documents every
option. Only one copy runs at a time. `--no-tray` runs without the icon (stop with Ctrl+C); run
from a terminal, it prints its log there too.

- Keys are numbered 0..14 row by row from the top-left; knobs are `left`, `middle`, `right`;
  wheels are `left`, `right`. Turn bindings follow the direction for `volume` and `scroll`, or take
  separate `clockwise` / `anticlockwise` actions.
- Actions: key combinations, typed text, media keys, exact master volume steps, scrolling,
  starting programs, switching profiles, and macros: several of those in a row, with pauses
  (`{ macro = [{ keys = "ctrl+a" }, { wait = 100 }, { keys = "ctrl+c" }] }`).
- Keys, knobs and the dial can do something else when held (`hold`) or pressed twice
  (`double`). A control with only a press action still fires the moment it goes down; with a
  hold, a short press fires on release; with a double press, a short press waits a moment
  (300 ms) for a second one. `[timing]` sets `hold_ms` and `double_ms`.
- Live keys and dial: a key with `show = "..."`, or the dial's `screen`, shows a reading that
  keeps itself up to date: `clock` (in Windows' own time and date format), `volume`,
  `app_volume` (the app in front), `mic`, `cpu`, `ram`, `gpu`, `timer`, `weather`, `cpu_temp`,
  `gpu_temp`, or `now_playing` (the cover, or title,
  of whatever plays in an app that shows in Windows' media controls). Percentages get a level
  bar on keys and a ring on the dial. A key or screen is only sent again when what it shows
  changes, and the GPU counters and media session are only read while something shows them.
- Per-app volume: `{ app_volume = 2 }` changes the volume of the app in front, and
  `{ app_volume = { app = "spotify", step = 2 } }` a named one, as Windows' volume mixer does.
  On a turn it follows the direction.
- Microphone and devices: `{ mic = "mute" }` turns the default microphone off or back on, and
  `{ mic = 5 }` changes its level (on a turn, following the direction). `{ output = "next" }`
  makes the next playback device the default, and `{ output = "Headphones" }` the first one
  whose name has that in it; `input` does the same for microphones. These set the default
  for every app, calls included, as Windows' Sound settings do.
- Brightness: `{ brightness = 10 }` makes every monitor 10 % brighter through its own
  setting (DDC/CI, which most desktop monitors take and most laptop screens don't), and
  `{ brightness = { monitor = 2, step = 10 } }` one of them. `{ hub_brightness = -10 }` dims
  the keypad and dial screens until MisterHUB stops. On a turn both follow the direction.
- Games: `{ game_keys = "shift+f5" }` presses keys by their place on the keyboard (scan codes)
  and holds them a moment, for games that ignore ordinary shortcuts. `{ seek = 10 }` jumps
  ten seconds on in what's playing (on a turn, back when turned back), where the player lets
  others seek.
- More tiles: a clock can show another time zone (`zone = "Tokyo Standard Time"`, any of
  Windows' own; the key's label names the place). `{ timer = 25 }` starts a 25-minute
  countdown, or pauses and resumes it, and `{ timer = "stop" }` clears it; the `timer` reading
  shows it. `weather` shows the temperature and sky at the `[weather]` place
  (`place = "Berlin"` or `"52.52, 13.41"`, `units = "fahrenheit"` for °F), from
  [Open-Meteo](https://open-meteo.com), which needs no account: only the place is sent, at
  most every ten minutes while a tile shows it. `cpu_temp` and `gpu_temp` come from
  [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor)'s web
  server when it runs (Options > Remote Web Server > Run), and for an NVIDIA card from
  `nvidia-smi`, run as a program of its own so a fault in the driver can't stop MisterHUB.
- Toggle keys: a `[keys.toggle]` table gives a key a second state with its own label, colours,
  picture, icon and action. Each short press runs the action of the state the key is in and
  switches; the key shows which state it is in. The state lasts until MisterHUB stops.
- Key looks: a key can have an `icon` (with its own `icon_color`), a label at the
  `label_position` `"top"`, `"middle"` or `"bottom"` with a `label_size` in pixels (the key is
  72 across), and a picture that fills it or, with `image_fit = "fit"`, shows whole. An
  animated GIF plays on a key, and on the dial as its screen: MisterHUB draws each frame once
  and sends them in turn as ordinary pictures.
- Icons: `icon = "mute"` names one of about 90 common icons (play, mic, settings, folder…),
  which the system draws with its own icon font (Segoe Fluent Icons on Windows) and, where
  that has no such icon, from Tabler Icons. `icon = "tabler:brand-spotify"` or
  `"tabler-filled:heart"` takes any of [Tabler Icons](https://tabler.io/icons)' 7,000 (MIT),
  which Settings downloads on request (2.5 MB, from jsDelivr, checked against fixed SHA-256
  sums) into `icons\tabler` beside the config. Both kinds draw the same wherever MisterHUB
  runs.
- Looks that follow what's going on: `[[profiles.keys.looks]]` tables, each with a `when` (as
  for status lights) and any of `label`, `icon`, `image`, `color`, `text_color` and
  `icon_color`. While one holds the key takes on what it sets; the first that holds wins, and
  it lays over a toggle key's state.
- `[lighting]` sets the base, knob and slider LEDs (effect, colour, brightness), for all
  profiles or per profile, with a colour per knob if wanted. Profiles can use it to show which
  one is active. On Quit the LEDs go back to their own effect, as the screens go back to
  their logo.
- Status lights show what's going on, over the lighting: `[[status_lights]]` with
  `when = "mic_muted"` (or `muted`, `mic_in_use`, `camera_in_use`, `playing`,
  `timer_running`, `timer_done`, `always`), the `lights` they take (`all`, `base`, `knobs`,
  `sliders`) and an `effect`, `color` and `brightness`. A brightness of `"volume"` or `"mic"`
  follows that level, so the base can dim with the volume. For each module the first that
  applies wins; when none does, the profile's lighting comes back. `mic_in_use` and
  `camera_in_use` are what Windows' own "in use" icon shows.
- A screensaver: `[screensaver]` with `after` (minutes without a touch on the hub, 10 when
  left out) and `show`: `"dim"` (the default), `"off"`, `"clock"` (the time across the keys
  and on the dial) or `"picture"` (an `image` on the dial and spread across the keys; a GIF
  plays on both). `brightness` sets the screens' brightness meanwhile; with dim and off, the
  lights on the base, knobs and sliders dim or go out too. The touch that wakes the hub does
  nothing else; Settings (General) has it too.
- Ready-made profiles, from the **+** menu in Settings (**Ready-made profile…**): Media, Video
  calls (a mute key that turns red while the mic is off, Teams' and Zoom's shortcuts), Gaming
  (Game Bar, temperatures, the game's and Discord's volume) and Desktop and editing. Each is
  an ordinary profile once added, to change as you like.
- Profiles from Cooler Master's MasterHUB come over from the **+** menu in Settings: **Import
  profiles…** takes its exported `.mhz` files, and **Import from MasterHUB on this PC** takes
  the ones it keeps in `%APPDATA%\MasterHub`. Key pictures, shortcuts, links, apps, text,
  timers, multi-step keys, knobs, the dial, the wheels and the lighting come over; each extra
  keypad page or folder becomes a profile of its own, with keys that switch between them. What
  MisterHUB doesn't do (OBS, Discord, closing apps, lighting switches) is listed, and those
  keys are left empty. Pictures go in `imported\` beside the config.
- The hub and Settings show the same profile: picking, adding or importing one in Settings
  puts it on the hub (a new one once it's saved), and when the hub changes profile, Settings
  follows.
- **Export** in the same menu writes a profile, or all of them, to a `.misterhub` file with
  their pictures, which **Import profiles…** reads on another PC.
- Settings keeps a copy of the config in `backups\` each day it saves a change (the newest
  30), and General lists them to put one back.
- A profile can follow apps: `apps = ["obs64", "chrome: YouTube"]` makes it take over while
  OBS, or a Chrome window with YouTube in its title, is in front, and hands back when it isn't.
  Program names are the exe's, with or without `.exe`; case doesn't matter, and a title rule
  beats a plain one. Picking a profile by hand (tray, a key, settings) makes it the one to go
  back to, and it stays put until you change to another program. Each app belongs to one
  profile.
- `misterhubd --config <file> --preview <folder>` renders every profile's key faces and screens to
  PNG files without touching the hardware.

## Settings window

A picture of the hub: click a key, knob, wheel or the dial to choose what it does, and the
base strip or a module's light button for the LEDs. Each profile has a tab; the ★ marks the one
MisterHUB starts in. Modules that aren't plugged in are dimmed but can still be set up.

The board is laid out the way your modules sit on the base, turned the way they are turned, and
it follows along when you move one. Each connector on the base is a port of a USB hub inside it,
so the chain of hub ports down to a module says which connector it is on (`misterhub list`
shows it as `slot=`). A module may hang over the base's edge, and is drawn that way. A module
that isn't plugged in takes its usual spot if that is free, or waits below the base.

The **Horizontal / Vertical** switch at the top left says how the hub sits (lying flat or standing
up), kept as `orientation` in the config. The board turns to match, and MisterHUB turns the
pictures on the keys and the dial so they read upright on a standing hub. It's a choice rather
than read from the hub, as in the vendor app: the base has a tilt sensor, but on the base tested
it reported "flat" in every position.

Settings is light or dark like Windows, or always one or the other (General › **This window**,
kept as `theme` in the config). Only the window changes: the picture of the hub stays black,
like the hub.

The slot table agrees with [HubDeck](https://github.com/Przemotar/hubdeck)'s, which was checked
on hardware, wherever the vendor app's own layout agrees with itself; HubDeck's notes on the
tilt switch and over-the-edge modules are where those two came from, and its per-app profiles,
hold and double-press actions, macros, live keys, per-app volume, local API and MCP server are
where ours came from.

- Keys: action, label, background and text colour, picture. **Record** captures a shortcut.
  Right-click a key (or Ctrl+C / Ctrl+X / Ctrl+V, Ctrl+Shift+V for its look only, Delete) to
  copy it to another; drag one key onto another to swap them. A profile can copy every key
  from another profile.
- Dial, knobs and wheels: one action for both directions, or one for each; a press action.
- Press, hold and press-twice actions for keys, knobs and the dial; **Several steps** builds a
  macro. The hold and double-press times are under General.
- A key's face, or the dial's screen, can be a **Live reading** instead of a label or picture.
- Lighting: for every profile or one, for all LED modules or one kind, with what each module
  ends up showing.
- Profiles: the apps each follows, with the programs open now offered as suggestions.
- General: start-up profile, press timing, font, and the switch for scripts and AI assistants,
  with the line to paste for Claude Code or Claude Desktop.
- Changes save themselves a moment after you make them, and the service applies them within a
  second, so the hub follows along as you edit (**Save** or Ctrl+S saves at once). A change
  that isn't valid yet waits, marked, until it is. Comments and layout in the file are kept, and
  the version before the first save is kept as `config.toml.bak`. Undo and redo with Ctrl+Z /
  Ctrl+Y; they save too.

It is the same exe (`misterhubd --settings`) in a window of its own, so the hub keeps working
while it is open. It uses the WebView2 runtime that comes with Windows 10 and 11.

## Scripts and AI assistants

With `[api] enabled = true` (Settings > General), MisterHUB answers HTTP on `127.0.0.1` only,
port 4746 unless `port` says otherwise. Every request needs `Authorization: Bearer <token>`;
the token and port are in `api.json` beside the config, and the token stays the same across
restarts. Requests addressed to any other host name are refused, so web pages can't reach it.

| Request                | Body                                                         |
|------------------------|--------------------------------------------------------------|
| `GET /api/status`      | (active profile, profiles, app in front, modules, messages)  |
| `POST /api/profile`    | `{"name": "media"}`                                          |
| `POST /api/follow`     | `{"on": false}` (profiles that follow the app in front)      |
| `POST /api/press`      | `{"control": "key:3", "how": "hold"}`: what that control does |
| `POST /api/action`     | `{"action": {"media": "play_pause"}}`: any config action     |
| `POST /api/message`    | `{"key": 3, "text": "Build done", "seconds": 10, "color": "#2E7D32"}`; `"text": ""` clears it |
| `GET /api/config`      | (the whole config as JSON)                                   |
| `PUT /api/config`      | `{"config": {...}}`: the whole config, changed; refused if invalid |

Controls are `key:0` to `key:14` (row by row from the top left), `dial`, and `knob:left`,
`knob:middle`, `knob:right`. Actions are written as in the config. A message covers a key for
that many seconds (0: until cleared), whatever profile is showing. A config sent with `PUT` is
saved the way the settings window saves, comments kept, and the hub follows at once.

```powershell
$api = Get-Content "$env:APPDATA\MisterHUB\api.json" | ConvertFrom-Json
Invoke-RestMethod -Method Post "http://127.0.0.1:$($api.port)/api/message" `
  -Headers @{ Authorization = "Bearer $($api.token)" } -ContentType application/json `
  -Body '{"key": 0, "text": "Hello", "seconds": 5}'
```

`misterhubd --mcp` is an [MCP](https://modelcontextprotocol.io) server on stdin/stdout that
passes its tools (`get_status`, `switch_profile`, `follow_apps`, `press`, `run_action`,
`show_message`, `get_config`, `set_config`) to the running MisterHUB through this API. To
connect Claude Code:

```powershell
claude mcp add --scope user misterhub -- "C:\path\to\misterhubd.exe" --mcp
```

For Claude Desktop and other apps, add to `mcpServers` in their config:
`"misterhub": { "command": "C:\\path\\to\\misterhubd.exe", "args": ["--mcp"] }`. Add
`"--config", "<file>"` when MisterHUB runs with one. Settings > General shows both with this
PC's paths filled in. An assistant connected this way can do anything the settings window can,
including binding keys to programs; the server asks it to check with you before changing the
config or typing and starting things.

## Stream Deck plugins

MisterHUB runs plugins written for Elgato's Stream Deck: their actions can go on keys, the dial
and the knobs. Add a `.streamDeckPlugin` file under Settings > ⋯ > Plugins, then pick
"A plugin action" for a control. The plugin draws the key (pictures and titles) or the dial's
screen (its touch-strip layouts, centred on the round screen; knobs have no screen), and gets
presses and turns. An action's own settings page shows in the settings window.

- Plugins live in `Plugins` beside the config, their settings in `plugin-settings.json`, and
  what each one writes to its log in `%LOCALAPPDATA%\MisterHUB\plugins`.
- Plugins written in JavaScript need Node.js 20 or newer. MisterHUB uses the one on `PATH`, or
  fetches the official Node.js for Windows from nodejs.org when you ask (Plugins > Get Node.js),
  checks it against the published checksums, and keeps only `node.exe` in
  `%LOCALAPPDATA%\MisterHUB\node`.
- Plugins are programs and run as you: add only ones you trust. Each one is stopped with
  MisterHUB, and restarted (up to three times a minute) if it stops by itself.
- Older plugins that run as a web page (`CodePath` of an `.html` file) run in a hidden
  WebView2 window, which sees only that plugin's own files.
- Not supported: protected plugins from Elgato's Marketplace (encrypted for Elgato's app),
  profiles that come with plugins, multi-actions, and the touch strip's taps and swipes. MisterHUB shows itself to
  plugins as a Stream Deck + in Stream Deck 7.1, so plugins that check for those work.

In a config, a plugin action is `plugin = { action = "<action UUID>", id = "<any id>" }` on a
key, the dial or a knob, in place of what it would otherwise do; the id ties the control to
its saved settings and must not repeat within a profile.

`examples/plugins` has a small test plugin (a counter and a toggle for keys, and a level for
the dial and knobs) written in Rust. `examples\plugins\pack.ps1` builds it and packs
`io.misterhub.test.streamDeckPlugin` to add.
## Command-line tool

For poking at the hardware directly (close `misterhubd` and the vendor app first):

```powershell
cargo run -p misterhub-cli -- list
cargo run -p misterhub-cli -- watch --raw
cargo run -p misterhub-cli -- host-mode keypad true
cargo run -p misterhub-cli -- backlight keypad 60
cargo run -p misterhub-cli -- key-color 0 FF0000
cargo run -p misterhub-cli -- key-image 0 some-picture.png
cargo run -p misterhub-cli -- screen-image dial some-picture.png
cargo run -p misterhub-cli -- led-brightness knobs 255 100
```

## Layout

- `crates/misterhub-proto`: device table, packet encoders/decoders, HID descriptor parser. Pure, unit-tested.
- `crates/misterhub-device`: `hidapi` I/O and image preparation.
- `crates/misterhub-cli`: the `misterhub` command-line tool.
- `crates/misterhub-daemon`: `misterhubd`, the background service (config, actions, rendering, Core Audio volume,
  tray icon, start with Windows) and the settings window (`settings/`: a WebView2 page, HTML/CSS/JS embedded
  in the exe).

## Licence

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT), at
your option. Unless you state otherwise, any contribution you submit for inclusion in this work,
as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms.
