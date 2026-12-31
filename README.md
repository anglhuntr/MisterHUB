# MisterHUB

Open-source software for the **Cooler Master MasterHUB** modular control hub: an alternative
to Cooler Master's own app. Native Rust, one small exe, no account, no telemetry.

Not affiliated with or endorsed by Cooler Master. It's an independent implementation written
from the protocol notes in [`docs/`](docs/protocol.md), with no vendor code or assets.

**[Download the latest release](https://github.com/anglhuntr/MisterHUB/releases/latest)**
(Windows installer or portable zip; Mac and Linux previews).

![Settings: the hub with its lit base, real key pictures and dial, and the selected key's settings beside it](docs/screenshots/settings-dark.png)

## What it does

- **Set up the hub like a Stream Deck.** Drag ready-made actions onto keys, knobs, wheels and
  the dial, then pick a title, icon and color. The picture of the hub matches how your modules
  sit on the base, and shows the same key pictures and lights as the hub itself.
- **Actions:** shortcuts, typed text, media keys, volume (master, per app, mic), audio devices,
  monitor brightness, programs and websites, closing apps, sounds, macros, game hotkeys, timers,
  lighting, profile switches,
  push to talk, a monitor's input. Keys can also act on a hold or a double press, toggle between
  two states, repeat while held, or ask for a second press first. A key for an app shows when
  it's open and (on Windows) brings it forward, and one that didn't work says so.
- **Several jobs per knob:** a press goes on to the next one, with its own color, on the knobs and
  the dial. A note on the PC's screen says what a turn did.
- **Automatic actions:** something happens when the PC is locked, a call starts, an app comes to
  the front or it's evening, with no key pressed.
- **Macros:** record one by pressing the keys, type its keys in a row, or build it step by step.
  A macro can hold a key down while others are pressed, and a second press stops it.
- **Your own soundboard:** drop your sounds in, listen, name and order them, and it's on the keys.
  With loops, fades, and a device of its own so calls and games hear it. Ready-made ones are in
  the gallery.
- **Key styles:** soft gradient, solid, glow or classic, for one profile or all of them at once,
  with rings and graphs for live levels.
- **Key looks:** 7,000 icons built in, or your own logo or picture, colors, label size and
  place, GIFs, and looks that change with a
  condition (muted, recording, a timer running, the app in front, the time of day, a busy PC).
- **Live keys and dial:** clock (any time zone), volume, CPU, memory, GPU, disk, network,
  battery, temperatures, weather, timer, stopwatch, and what's playing with its cover art. GIFs
  play on keys and the dial.
- **Three profiles to start with:** Home, Media and Gaming.
- **Profiles** that switch with the app in front (`obs64`, `chrome: YouTube`), or stay put when
  you pin one, with pages of keys. A [gallery](https://github.com/anglhuntr/MisterHUB-profiles)
  of ready-made ones for popular apps and games, and for media, calls and everyday work (each
  shown with a safety review before it's added), and import from Cooler Master's MasterHUB and
  from Stream Deck profiles.
- **Faders** that set the master, mic or an app's volume (or several apps' at once),
  monitor or hub brightness, a MIDI controller, an OBS or Streamlabs source's volume or a Home
  Assistant light.
- **Lighting** for the base, knobs and faders, per profile. Status lights show a muted mic,
  a camera in use or a running timer.
- **Connections:** OBS Studio (scenes, sources, filters, transitions, recording, streaming, replay
  buffer, studio mode, muting; keys show what's on air),
  Streamlabs Desktop, Twitch (clips, markers, ads, chat), Discord (mute, deafen, voice
  channels), Home Assistant (keys show temperatures, lights and doors, and switch them) and MIDI.
- **Ideas:** ready-made sets of keys (music, calls, Teams, Zoom, OBS, focus time, Windows
  shortcuts and more) that go on with one click.
- **A menu on the dial:** turn to choose, press to run.
- **On screen and on your phone:** the keys, dial, knobs and faders in a small window on the
  computer, or on a phone or tablet on your network, with or without a hub
  ([more below](#on-your-screen-and-your-phone)).
- **Stream Deck plugins** on keys, the dial and the knobs, inside multi-step actions, and with
  the profiles they come with. A catalog of free ones that were checked to run adds and updates
  them from their authors' own pages.
- **Claude Code sessions** on keys: working, done, or waiting for you. Press one to go to its
  window, or allow and deny what Claude asks from the hub (off until you turn it on).
- **Behaves well:** a screensaver, dark when the PC sleeps or the monitors turn off, the hub
  handed back to its firmware on exit, light or dark theme, changes saved as you make them,
  and a short tour the first time.
- **Languages:** English, Spanish, French, German, Japanese and Simplified Chinese.
- **Scripts and AI assistants:** a local HTTP API and an MCP server (off until you turn it on).

| A gallery of profiles, with each app's and game's logo | Your own soundboard |
|---|---|
| ![The profile gallery in Settings: shooters and other games, each with its logo and what its keys do](docs/screenshots/gallery.png) | ![Making a soundboard: its keys on the left, its sounds on the right, each with an icon, a name and a button to listen](docs/screenshots/make-soundboard.png) |

| A soundboard on the hub | General settings |
|---|---|
| ![The Rust soundboard on the hub, with the helicopter key's sound settings beside it](docs/screenshots/soundboard.png) | ![The General page: start-up, appearance, language, presses and sounds](docs/screenshots/general.png) |

| Recording a macro | Ideas: a set of keys in one click |
|---|---|
| ![Recording a macro: Ctrl is held while W, S, D, A and W are pressed, with the pauses between](docs/screenshots/record-macro.png) | ![The Ideas dialog, with sets for music, focus time, the PC's readings and lights](docs/screenshots/ideas.png) |

| A menu on the dial | Four styles for the keys |
|---|---|
| ![Settings with the dial selected and a menu on it](docs/screenshots/dial-menu.png) | ![The keypad's settings with the four key styles: soft gradient, solid, glow and classic](docs/screenshots/key-styles.png) |

| Lighting, shown on your hub | Connections: OBS, Streamlabs, Twitch, Discord and more |
|---|---|
| ![The Lighting page: the lit hub beside the effects, colors and brightness](docs/screenshots/lighting.png) | ![The Connections page: OBS Studio, Streamlabs Desktop, Twitch, Discord, Claude Code, Home Assistant and MIDI](docs/screenshots/connections.png) |

| The hub on a phone or this screen | Plugins, added from their authors' pages |
|---|---|
| ![The Phone & Screen page, to show the hub in a window or on a phone](docs/screenshots/screens.png) | ![The plugin catalog: calendar, clocks, Sonos, OBS, Docker and more](docs/screenshots/plugins.png) |

| Claude Code sessions on keys | Automatic actions |
|---|---|
| ![Keys for Claude Code sessions: one asks, one works, one is done](docs/screenshots/claude.png) | ![The Automatic page: the lights go off while the PC is locked, and the base turns red during a call](docs/screenshots/automatic.png) |

## On your screen and your phone

<p>
  <img src="docs/screenshots/on-screen.png" width="64%" alt="The hub in a window on the computer: keys, dial and knobs">
  <img src="docs/screenshots/phone.png" width="31%" alt="The same hub on a phone's screen">
</p>

- **On the computer:** pick **Show the hub on screen** in the tray menu. The window stays on top
  and leaves the keyboard with the app you're in, so shortcut keys still reach it.
- **On a phone or tablet:** in Settings › Phone & Screen, turn **Phones and tablets** on, pick
  **Link a phone** and scan the code. There's no app to install.

Phones are off until you turn them on. Each one has a key of its own that you can take back in
Settings, and what's shown and pressed is encrypted. The page itself loads without encryption,
so use it on a network you trust, never on public Wi-Fi. If a phone can't reach MisterHUB, check
that Windows has your home network set to **Private** and that MisterHUB is allowed on private
networks. The [guide](docs/guide.md#the-hub-on-screen-and-on-phones) has the details.

## Getting started

1. Quit Cooler Master's MasterHUB app, including its tray icon, and turn it off in
   Task Manager › Startup apps. Otherwise it takes the screens back.
2. Download MisterHUB from [Releases](https://github.com/anglhuntr/MisterHUB/releases):
   - **MisterHUB-Setup-<version>.exe** installs it for your Windows account (no admin
     needed), with a Start menu entry and an uninstaller. It tells you when there's a newer
     version and can update itself.
   - **MisterHUB-<version>-portable.zip**: unpack it anywhere and run `MisterHUB.exe`. It
     keeps its settings in a `data` folder beside it, so it can live on a USB stick.

   Neither is code-signed yet, so Windows may say *Windows protected your PC*: click
   **More info › Run anyway**. Or build it yourself (Rust stable and the MSVC build tools):
   `cargo build --release`, then run `target\release\MisterHUB.exe`.
3. Click the tray icon to open Settings. The tray menu also has the profiles,
   **Start with Windows** (in Settings › General too), the log and **Quit**.

The config lives in `%APPDATA%\MisterHUB\config.toml`. Settings writes it for you, and every
option is documented in [`examples/config.toml`](examples/config.toml). For the details on
actions, readings, the API and plugins, see the **[guide](docs/guide.md)**.

## What it connects to

No account and no usage data. MisterHUB goes online only for these:

- **Updates:** once a day it asks GitHub for the newest release (About › Updates turns it off).
- **Weather keys:** [Open-Meteo](https://open-meteo.com), for the place you type in.
- **When you ask:** the profile gallery (GitHub, with each app's logo from where its publisher
  shows it: Steam, the Microsoft Store, the App Store, Wikimedia or GitHub), the plugin
  catalog and its plugins (GitHub;
  a download must match the catalog's checksum) and Node.js for plugins (nodejs.org; the
  download must match a checksum list signed by the Node.js team).
- **What you set up yourself:** OBS, Streamlabs Desktop, Twitch, Discord, Home Assistant, the
  plugins you add, the local API, and phones you link, which reach MisterHUB over your own
  network.

## Status

Tested on Windows 11 with a base, 15-key LCD pad, dial, 3-knob module, scroll wheels and
5-fader module.

| Works | Built, not yet tried for real |
|---|---|
| Keys, dial, knobs, wheels, faders, LEDs, hot-plug | macOS and Linux on a hub |
| Settings, profiles, gallery, import and export | Going dark at sleep and shutdown |
| Live tiles, GIFs, icons, screensaver, languages | OBS, Streamlabs, Twitch, Discord, Home Assistant and the video-call profiles with the real apps |
| Monitors-off handling, MIDI | Native-speaker checks of the translations |
| Installer, portable zip, update check | The hub on Android phones and on tablets |
| Stream Deck plugins (Node.js and native) | The dial's menu, lighting keys and the dots on app keys on a hub |
| The hub on screen and on an iPhone | Push to talk, monitor inputs and Claude Code keys on a hub |
| Claude Code sessions, Allow and Deny, with the hub on screen | Catalog plugins together with the app or device they are for |

Not done yet: code signing. Won't be done: firmware updates (bricking risk).

**Known quirk:** at some angles the base keeps reporting that it's moving, with or without
MisterHUB running. Windows counts each report as you using the PC, so the monitors won't turn
off and the PC won't sleep. Laying the hub flat stops it. MisterHUB notices and says so in
Settings and the tray.

### macOS and Linux (preview)

Releases also have **MisterHUB-<version>-macos-arm64.zip** for Apple silicon Macs and
**MisterHUB-<version>-linux-x86_64.tar.gz** for 64-bit Linux, but nobody has tried these
builds on a hub yet. The keys, dial, knobs, wheels, faders, lights, profiles, Settings and tray
work the same way, with **Start at sign-in** in place of Start with Windows. Not there yet:
what's playing, GPU load, monitor brightness, MIDI, other time zones, the installed-apps list,
bringing an open app forward, the note on the screen, noticing that the computer is locked,
and plugins that come as Windows programs; on Macs also CPU and memory load and picking the
audio device. The Mac app isn't notarized, so open it the first
time with right-click › Open. On Linux, install the udev rule that comes with it (see its
`INSTALL.txt`).

## For developers

```powershell
cargo test --workspace
node tests/settings/run.js   # the Settings window, in Chrome or Edge (Node 22 or later)
cargo run -p misterhub-cli -- list          # modules, ports and slots
MisterHUB --quit                           # ask the running copy to quit (the installer uses it)
cargo run -p misterhub-cli -- watch --raw   # input reports as they come
MisterHUB --config <file> --preview <dir>  # render every key and screen to PNGs
```

| Crate | What it is |
|---|---|
| [`misterhub-proto`](crates/misterhub-proto) | Device table, packet encoders and decoders. Pure and unit-tested. |
| [`misterhub-device`](crates/misterhub-device) | HID I/O and image preparation. |
| [`misterhub-cli`](crates/misterhub-cli) | The `misterhub` command-line tool for poking at the hardware. |
| [`misterhub-daemon`](crates/misterhub-daemon) | `MisterHUB.exe`: the service, tray icon and Settings window (WebView2). |

Protocol notes are in [`docs/protocol.md`](docs/protocol.md). Only safe commands are used:
nothing that writes firmware or the modules' flash.

## Thanks

[HubDeck](https://github.com/Przemotar/hubdeck) checked the module slot table on hardware and
was the source of several ideas: per-app profiles, hold and double press, macros, live keys,
per-app volume, the local API and the MCP server.

## Security

Please report security problems privately, as [SECURITY.md](SECURITY.md) explains, not in an
issue.

## License

Either [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
Contributions are dual licensed the same way unless you say otherwise.
