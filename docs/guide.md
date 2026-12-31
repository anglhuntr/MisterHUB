# MisterHUB guide

The details behind the [README](../README.md): the tray menu, the config file, every action and
reading, the settings window, the local API and Stream Deck plugins. Every option is also
documented in [`examples/config.toml`](../examples/config.toml).

## Tray menu

`MisterHUB.exe` runs in the notification area. Started by hand it opens the settings window too;
at sign-in it starts with `--background` and stays in the tray, and so it does after an update,
unless Settings was open: then that opens again, on the page it was on. Left-click
its icon to open the settings window, which opens where it was last, at the same size.
The right-click menu shows how many modules are connected and has:

- **Settings…**: the settings window (below).
- **Show the hub on screen**: the hub in a small window (see The hub on screen and on phones).
- **Profile**: switch profiles.
- **Follow the app in front**: turns app profiles (below) on or off. While one has taken over,
  the menu shows which program it is for.
- **Stay on this profile**: keeps the hub on the profile it's on, whatever app is in front,
  until you untick it or MisterHUB restarts.
- **Advanced › Reload config** and **Edit config…** (opens the file in Notepad). Saved changes are also
  picked up on their own within a second; a config with errors is ignored and the old one kept,
  with the reason in the log.
- **Advanced › Open log**: `%LOCALAPPDATA%\MisterHUB\MisterHUB.log` (or `--log <file>`).
- **Start with Windows** (in Settings › General too): adds or removes `MisterHUB` under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, pointing at the exe it was ticked from
  (with `--background`).
- **Update to MisterHUB <version>…**: shown when a newer version is out (see Updates).
- **Quit**: the screens go back to their stored logo and the LEDs to their own effect.

Starting `MisterHUB.exe` again while it runs (from the Start menu, say) opens Settings.
`MisterHUB --quit` asks the running copy to quit, as **Quit** does, and waits until it has.

## Installing, updating and portable copies

The setup (`MisterHUB-Setup-<version>.exe` from Releases) installs for the current Windows
account into `%LOCALAPPDATA%\Programs\MisterHUB`, without an admin prompt. It quits a running
MisterHUB first, can turn on **Start with Windows**, and starts MisterHUB when it's done.
Uninstalling (Windows Settings › Apps) asks whether to remove your settings and profiles too;
the answer No keeps them for next time.

**Updates.** Once a day MisterHUB asks GitHub's public list of releases whether there's a
newer version. Nothing about you or the PC is sent (only what any web request carries, such
as its address). When there is one, the tray menu and Settings say so. **Check for
updates** in Settings › About asks right away. **Update now**
downloads the new setup from GitHub, checks it against the SHA-256 GitHub lists for it, and
runs it quietly; MisterHUB restarts by itself, and Settings opens again if it was open. Turn the check off in Settings › About ›
Updates, or with `update_check = false` in the config. The last answer is kept in
`%LOCALAPPDATA%\MisterHUB\update.json`.

**Portable.** The portable zip has a `portable.txt` beside `MisterHUB.exe`. While that
file is there, everything MisterHUB keeps (config, profiles, pictures, log, plugins) goes in a
`data` folder beside the exe instead of `%APPDATA%` and `%LOCALAPPDATA%`. The one exception: in
a folder so deep that its paths get too long for Windows, the browser data of the settings
window and of plugins' pages goes in `%LOCALAPPDATA%\MisterHUB`. Saved passwords and tokens are
encrypted for one Windows account, so on another PC enter them again. To update a portable copy,
quit it and unpack the new zip over its folder; **Update now** opens the release page instead of
running a setup.

## The config file

Without `--config` it reads `%APPDATA%\MisterHUB\config.toml`, and writes a starter copy of
[`examples/config.toml`](examples/config.toml) there on first run; that file documents every
option. Only one copy runs at a time. `--no-tray` runs without the icon (stop with Ctrl+C); run
from a terminal, it prints its log there too.

- Keys are numbered 0..14 row by row from the top-left; knobs are `left`, `middle`, `right`;
  wheels are `left`, `right`. Turn bindings follow the direction for `volume` and `scroll`, or take
  separate `clockwise` / `anticlockwise` actions.
- Faders are `1` to `5` from the left (`[profiles.faders.1]`). Each `sets` a level to where it
  stands, bottom 0 % to top 100 %: `"volume"`, `"app_in_front"`, `{ app_volume = "spotify" }`
  (or several apps at once: `{ app_volume = ["spotify", "vlc"] }`), `"mic"`, `"brightness"` (every monitor) or `{ monitor = 2 }`, `"hub_brightness"`,
  `{ midi = { cc = 7 } }` (0 to 127, with an optional `device` and `channel`),
  `{ obs = "Mic/Aux" }` or `{ streamlabs = "Mic/Aux" }` (a source's volume) or `{ light = "light.desk" }` (a Home Assistant
  light; the bottom turns it off). A fader sends only when it moves, so nothing jumps when
  MisterHUB starts or the profile changes, and no faster than what it sets takes it. One that
  rests between two values and flickers between them counts as lying still. A `color`
  lights that fader's LED over the fader lighting.
- Actions: key combinations, typed text, media keys, exact master volume steps, scrolling,
  starting programs, switching profiles, and macros: several of those in a row, with pauses
  (`{ macro = [{ keys = "ctrl+a" }, { wait = 100 }, { keys = "ctrl+c" }] }`).
- Keys, knobs and the dial can do something else when held (`hold`) or pressed twice
  (`double`). A control with only a press action still fires the moment it goes down; with a
  hold, a short press fires on release; with a double press, a short press waits a moment
  (300 ms) for a second one. `[timing]` sets `hold_ms` and `double_ms`.
- MisterHUB can do things by itself, with no key pressed: `[[automatic]]` has a `when` (as for looks
  and status lights, or `"locked"`: the PC is locked, on Windows only), and an action for
  when that `starts`, one for when it `ends`, or both:

  ```toml
  [[automatic]]
  when = "locked"
  starts = { lights = "off" }
  ends = { lights = "on" }
  ```

  They go on in every profile and aren't part of one, so a profile you add from someone else does
  nothing unasked. What's so already when MisterHUB starts doesn't count as starting. Each rests two
  seconds after it did something, and none can answer Claude Code. In Settings they're under
  **Automatic**.
- A key can do its press action again and again while it's held: `repeat = 100`, every 100
  milliseconds (30 to 10000), for volume, undo or scrolling. It starts after a moment, stops when you
  let go or when it doesn't work, and waits for its own macro to end. A key with a `hold`, `double`,
  `toggle` or `confirm`, or one for Claude Code, doesn't repeat. In Settings it's under More options.
- Push to talk: `{ hold_keys = "f13" }` holds keys down for as long as you hold the key, the
  knob or the dial. Give the app the same keys. They go up when you let go, and also when the
  profile or page changes, the module is unplugged, the hub goes dark or MisterHUB stops, so
  nothing stays stuck. A control that holds keys has no `hold` or `double` of its own.
- Holding a key during a macro: as a step, `hold_keys` keeps its keys down while the steps after
  it run, for a menu that's only open while a key is held:
  `{ macro = [{ hold_keys = "ctrl" }, { wait = 100 }, { game_keys = "w" }, { game_keys = "s" }] }`.
  They go up when the macro ends, or sooner at `{ let_go = "all" }`. A macro runs to its end even
  if the profile changes meanwhile, and what it holds stays down until then; when the hub goes
  dark or MisterHUB stops, both end at once. If the keys can't be held, the rest of the macro is
  left out. In Settings the steps are **Keys held down** and **Let go of the keys**. Many online
  games don't allow macros: check the game's rules first.
- Stopping a macro: press the same key, knob or dial again while its macro runs. The rest of it
  is dropped, and the keys it holds go up. The press after that starts it from the beginning. On
  another page or profile the same key stops it too, and does what it does there. A macro that
  turning started stops when you turn the other way, or press that knob or dial; until it's over,
  more notches don't start it again. A line of the dial's menu stops only its own. A macro also
  ends when the part of the hub it was started on is unplugged.
- Making a macro in Settings: pick **Several steps**, then **Record…** and press the keys. Esc
  stops. Keys held down for others, or for long, are held in the macro too, and the pauses between
  them are kept unless you turn that off. Keys go by what they type on your keyboard. It hears keys only in that window while it says it's recording,
  and not the ones Windows keeps for itself, such as those with the Windows key. **Keys in a
  row…** makes steps from a list you type, such as `w s d a w`, with a key held down meanwhile if
  you like. Turn on **For a game** to have the keys pressed as game hotkeys.
- Asking first: a key with `confirm = true` (**Ask before it does it**) shows "Press again" on
  the first press, and does what it does only when pressed again within 4 seconds. `hold` and
  `double` aren't asked about.
- When something doesn't work (an app that isn't open, OBS that can't be reached, a sound file
  that's gone), the key it was on shows a red "!" for a few seconds, and Settings says why. The
  reason is in the log too.
- A menu on the dial: turn to choose a line, press to run it. The screen shows the chosen line
  between the ones before and after it. In Settings pick **Dial** › **A menu**, and click an
  action in the list, or drag it onto the dial, to add it as a line. In a config:
  `menu = [{ label = "Mute the mic", icon = "mic", action = { mic = "mute" } }, { label = "Work",
  action = { profile = "Work" } }]` under `[profiles.dial]`, up to 30 lines. It takes the place
  of the dial's turn, press and screen; `hold` and `double` still work. A profile built on
  another has its menu too, unless its own dial does something or has `menu = []`.
- Several jobs for one knob: under **More jobs**, add what else a knob or the dial should turn. A
  press then goes on to the next, round and round, and turning adjusts it; a hold or a double press
  still does what it's set to. Each job can light the knob in a color of its own, or show another
  reading on the dial's screen, so you can see which is on. In a config:
  `jobs = [{ label = "Hardness", color = "#00C853", turn = { clockwise = { keys = "shift+]" },
  anticlockwise = { keys = "shift+[" } } }]` under `[profiles.knobs.left]`, or with `screen = "mic"`
  in place of a color under `[profiles.dial]`; up to 8, after the control's own `turn`.
- Live keys and dial: a key with `show = "..."`, or the dial's `screen`, shows a reading that
  keeps itself up to date: `clock` (in Windows' own time and date format), `volume`,
  `app_volume` (the app in front), `mic`, `cpu`, `ram`, `gpu`, `timer`, `weather`, `cpu_temp`,
  `gpu_temp`, `net_down` and `net_up` (what comes in and goes out over the network), `disk` (how
  busy the disks are), `battery`, `stopwatch`, or `now_playing` (the cover, or title,
  of whatever plays in an app that shows in Windows' media controls). Percentages get a level
  bar on keys and a ring on the dial. A key or screen is only sent again when what it shows
  changes, and the GPU counters and media session are only read while something shows them.
- Per-app volume: `{ app_volume = 2 }` changes the volume of the app in front, and
  `{ app_volume = { app = "spotify", step = 2 } }` a named one, as Windows' volume mixer does.
  On a turn it follows the direction. `"mute"` in place of the step mutes the app, or unmutes
  it: `{ app_volume = "mute" }`, `{ app_volume = { app = "spotify", step = "mute" } }`.
  `app = ["spotify", "vlc"]` does the same to several apps together. An app is found on
  whichever speakers or headphones it plays, not only the default ones.
- A knob or the dial that turns the volume, an app's volume or the microphone's level mutes
  what it turns when pressed: Settings sets that up when you pick such a turn (**Press** ›
  **Mute**), unless the press already does something else. **Something else** gives the
  press its own action.
- Microphone and devices: `{ mic = "mute" }` turns the default microphone off or back on, and
  `{ mic = 5 }` changes its level (on a turn, following the direction). `{ output = "next" }`
  makes the next playback device the default, and `{ output = "Headphones" }` the first one
  whose name has that in it; `input` does the same for microphones. These set the default
  for every app, calls included, as Windows' Sound settings do.
- Brightness: `{ brightness = 10 }` makes every monitor 10 % brighter through its own
  setting (DDC/CI, which most desktop monitors take and most laptop screens don't), and
  `{ brightness = { monitor = 2, step = 10 } }` one of them. `{ hub_brightness = -10 }` dims
  the keypad and dial screens until MisterHUB stops. On a turn both follow the direction.
- A monitor's input: `{ monitor_input = { input = "hdmi1" } }` switches the first monitor to
  that input, and `{ monitor_input = { monitor = 2, input = ["dp1", "hdmi1"] } }` the second one
  to the next of those each time. The names are `dp1`, `dp2`, `hdmi1`, `hdmi2`, `usbc`, `dvi1`,
  `dvi2`, `vga1` and `vga2`; a monitor whose maker numbers them differently takes the number
  itself (`input = 144`). It uses DDC/CI, as the brightness does.
- Games: `{ game_keys = "shift+f5" }` presses keys by their place on the keyboard (scan codes)
  and holds them a moment, for games that ignore ordinary shortcuts. `{ seek = 10 }` jumps
  ten seconds on in what's playing (on a turn, back when turned back), where the player lets
  others seek.
- Closing apps: `{ close = "spotify" }` closes an app's windows as their close button does, so
  it can ask about unsaved work; `{ close = "app_in_front" }` closes the window in front. An app
  goes by its program's name or the name the Start menu gives it. `{ close = { app = "spotify",
  force = true } }` ends it at once, unsaved work and all.
- Sounds: `{ sound = "sounds/ding.mp3" }` plays a file (from the config's folder, or a full
  path), and `{ sound = { folder = "sounds", volume = 50 } }` a random one from a folder, another
  each time. Pressed again while it plays, it stops; `again = "restart"` starts it over and
  `"overlap"` plays it on top. `{ sound = "stop" }` stops them all. MP3, WAV, M4A, AAC, WMA,
  FLAC, OGG and Opus; on Linux it needs PipeWire's `pw-play`, mpv or ffmpeg. Sound files don't
  go along when a profile is exported.
  - `loop = true` plays it over and over until it's stopped, and on Windows `fade_in = 2` and
    `fade_out = 2` bring it up and let it die away in as many seconds, up to 10.
  - `output = "CABLE Input"` plays it on another device than Windows' own, by part of its name, and
    `output = ["default", "CABLE Input"]` on both, so you hear it too (Windows only). That's how a
    call or a game hears your sounds: install a virtual audio cable, play them on it, and choose
    the cable as the microphone there. `push_to_talk = "v"` holds a key down meanwhile.
  - `[sounds]` with `output` and `push_to_talk` says both once for every sound (**Settings ›
    General › Sounds**).
  - **Add › Make a soundboard…** makes a profile out of your own sounds, a key for each: drop files
    or a folder on it (or pick them), listen to them, name and order them, and give each its own
    icon or logo. Sounds and pictures can be dropped straight onto the hub's keys in Settings as
    well. Dropped files are copied to `sounds\mine`
    and `pictures\mine` next to `config.toml`; picked ones play from where they are.
- Lighting from a key: `{ lighting = { effect = "breathing", color = "#FF0000" } }`, with a
  `brightness` and the `lights` it's for (`all`, `base`, `knobs`, `sliders`) if wanted, goes over
  the profile's lighting. The same again takes it off, and so do `{ lighting = "profile" }` and
  switching profiles.
- On Windows, a key for an app (one with `running`) brings the app's window forward when it's open,
  and goes on to the app's next window when pressed again; otherwise it starts the app.
  `start_again = true` (**Bring it forward when it's open**, off) starts it on every press. So does
  a key that hands the app something to open, such as `run = ["chrome.exe", "https://…"]`.
- A key with `running = "Spotify"` has a green dot in its corner while that app has a window
  open. Keys dragged from Settings' **Apps** list have it, and close the app when held; both can
  be turned off under the key's action.
- OBS Studio (28 or later, with Tools › WebSocket Server Settings › Enable WebSocket server):
  `{ obs = "record" }` starts or stops recording; also `"stream"`, `"pause"` (the recording),
  `"replay"` (saves the replay buffer) and `"virtualcam"`; `{ obs = { scene = "Gaming" } }`
  switches scene and `{ obs = { mute = "Mic/Aux" } }` mutes or unmutes a source.
  `{ obs = { source = "Webcam", scene = "Desk" } }` shows or hides a source (in the scene on air
  without a `scene`; `show = true` or `false` always does the one), and `{ obs = { filter =
  "Blur", source = "Webcam" } }` turns a filter on or off (`on = true` or `false`).
  `{ obs = { transition = "Fade", duration = 300 } }` picks the transition from then on.
  `"replay_buffer"` starts or stops that, `"studio_mode"` turns studio mode on or off,
  `{ obs = { preview = "Desk" } }` picks its preview and `"transition"` puts that on air.
  A key for OBS has a dot in its corner while what it does is on: red for the scene on air,
  recording, streaming and a muted source, green for the rest. `dot = false` leaves it out, and
  a key with looks or a second state of its own shows those instead. `[obs]` in
  the config turns it on (`address = "ws://127.0.0.1:4455"` is the usual one), and key looks
  can use `when = "obs_recording"` or `"obs_streaming"`.
- Streamlabs Desktop, open on this computer: `{ streamlabs = "record" }`, `"stream"`, `"replay"`
  (saves the replay buffer), `"replay_buffer"`, `"studio_mode"` and `"transition"`, and
  `{ streamlabs = { scene = "Gaming" } }`, `{ streamlabs = { mute = "Mic/Aux" } }` and
  `{ streamlabs = { source = "Webcam", scene = "Desk", show = true } }`, all as for OBS. An empty
  `[streamlabs]` in the config turns it on; there is nothing else to set up. Key looks can use
  `when = "streamlabs_recording"` or `"streamlabs_streaming"`.
- Twitch, for the channel you're signed in to: `{ twitch = "clip" }`, `"marker"` (or
  `{ twitch = { marker = "Boss fight" } }`), `"snooze_ad"`, `"clear_chat"`, `"slow_chat"`,
  `"followers_only"`, `"subscribers_only"`, `"emotes_only"` and `"shield"` (each on or off), and
  `{ twitch = { ad = 60 } }` (30 to 180 seconds, in steps of 30), `{ twitch = { title = "…" } }`
  and `{ twitch = { say = "…" } }` (in your own chat). Clips, markers and ads work only while
  you're live; ads are for affiliates and partners.
- Discord's desktop app: `{ discord = "mute" }`, `"deafen"`, `"push_to_talk"` and
  `"noise_suppression"` (each on or off), `"leave"`, and `{ discord = { join = "<channel id>" } }`,
  which leaves again when pressed in that channel. Key looks can use `when = "discord_muted"`,
  `"discord_deafened"` or `"discord_in_voice"`.
  `{ discord = { soundboard = "<sound id>" } }` plays one of Discord's own soundboard sounds in the
  voice channel you're in, with `server = "<server id>"` for a server's. Settings lists the sounds,
  where Discord tells which there are.
- Keys for these three have the same dot as OBS's while what they do is on.
- Twitch and Discord need an application of your own, which is free, and its ID, which isn't a
  secret (`[twitch]` and `[discord]` with `client_id = "…"`, or **Settings › Connections**,
  where you sign in too):
  - Twitch: [register an application](https://dev.twitch.tv/console/apps/create) with
    `http://localhost` as the redirect address and **Public** as the client type, and copy its
    client ID. Signing in opens Twitch's page, where you allow it.
  - Discord: make an application on the [developer page](https://discord.com/developers/applications),
    switch on **Public Client** under OAuth2, add the redirect `http://localhost`, and copy its
    application ID. Discord itself then asks whether to allow it. An application Discord hasn't
    approved works only for its owner and the testers they invite.
- Home Assistant: `{ home_assistant = { service = "light.toggle", entity = "light.desk" } }`
  calls a service, with any extra `data = { brightness_step_pct = 10 }`. `[home_assistant]`
  gives its address (`url = "http://homeassistant.local:8123"`).
  Keys show how things are, read every two seconds while they're on the hub: a key with
  `show = "home"` and `entity = "sensor.living_room"` shows that reading, a light's brightness or a
  state such as Open, with its name or the key's label under it. A key that switches something has a
  green dot while it's on (`dot = false` leaves it out). Looks and status lights can use
  `when = { home = { entity = "light.desk" } }`, for on, open, unlocked, playing or home, or one state
  as Home Assistant writes it: `{ entity = "climate.hall", is = "heat" }`.
- The OBS password and the Home Assistant token are set in **Settings › Connections**. MisterHUB
  keeps them encrypted for your Windows account in `%LOCALAPPDATA%\MisterHUB\secrets.bin`,
  never in the config, so sharing a config or a profile never shares them. **Test** tries what's
  in the box, before it's saved.
- Both work encrypted, with the system's own TLS: `https://` for Home Assistant, and `wss://` for
  OBS behind a TLS proxy (OBS doesn't encrypt by itself). Settings warns when an address beyond
  your home network is plain `http://` or `ws://`, since the token or password would cross the
  internet readable.
- MIDI: `{ midi = { note = 60 } }` plays middle C for a moment; `{ midi = { cc = 7, value = 100
  } }` sends a control change and `{ midi = { program = 5 } }` a program change. Add `channel`
  (1 to 16) and `device` (part of the output's name; the first output otherwise). To reach a
  music app, send to a virtual port such as loopMIDI.
- More tiles: a clock can show another time zone (`zone = "Tokyo Standard Time"`, any of
  Windows' own; the key's label names the place). `{ timer = 25 }` starts a 25-minute
  countdown, or pauses and resumes it, and `{ timer = "stop" }` clears it; the `timer` reading
  shows it. `{ stopwatch = "start" }` starts, pauses and resumes a stopwatch, `"reset"` sets it
  back to zero, and the `stopwatch` reading shows it. `weather` shows the temperature and sky at the `[weather]` place
  (`place = "Berlin"` or `"52.52, 13.41"`, `units = "fahrenheit"` for °F), from
  [Open-Meteo](https://open-meteo.com), which needs no account: only the place is sent, at
  most every ten minutes while a tile shows it. `cpu_temp` and `gpu_temp` come from
  [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor)'s web
  server when it runs (Options > Remote Web Server > Run), and for an NVIDIA card from
  `nvidia-smi`, run as a program of its own so a fault in the driver can't stop MisterHUB.
- Toggle keys: a `[keys.toggle]` table gives a key a second state with its own label, colors,
  picture, icon and action. Each short press runs the action of the state the key is in and
  switches; the key shows which state it is in. The state lasts until MisterHUB stops.
- Key looks: a key can have an `icon` (with its own `icon_color`), a label at the
  `label_position` `"top"`, `"middle"` or `"bottom"` (with an icon: above it, over it faded, or
  below it; `"over_top"` and `"over_bottom"` put it over the icon at its top or bottom), `display`
  `"icon"` or `"label"` to show only one of the two (an icon on its own fills the key; beside a
  title it shrinks to make room), with a `label_size` in pixels (the key is
  72 across), and a picture that fills it or, with `image_fit = "fit"`, shows whole. An
  animated GIF plays on a key, and on the dial as its screen: MisterHUB draws each frame once
  and sends them in turn as ordinary pictures.
- Icons: `icon = "mute"` names one of about 90 common icons (play, mic, settings, folder…),
  which the system draws with its own icon font (Segoe Fluent Icons on Windows) and, where
  that has no such icon, from Tabler Icons. `icon = "tabler:brand-spotify"` or
  `"tabler-filled:heart"` takes any of [Tabler Icons](https://tabler.io/icons)' 7,000 (MIT),
  which are built into MisterHUB and draw the same wherever it runs. `icon =
  "picture:logos/mine.png"` is your own logo or picture (PNG, JPG or GIF), from the folder
  `config.toml` is in: in Settings, **Choose… › My own picture…**, or drop the file on the key.
- Key styles: `style` under a profile's `[profiles.keypad]` says how all its keys are drawn, and
  the dial's menu and readings with them. `"gradient"` (shaded colors), `"solid"` (flat ones)
  and `"glow"` (black keys whose icons shine in the key's color) have solid versions of the
  common icons and of 85 of Tabler's, and draw Tabler's other thin icons with thicker lines. They
  also have dark writing on light colors, larger clocks, pictures for the weather and rings
  for levels; `"classic"`, or no `style`, is how keys looked before 0.3.5. Settings › Keypad has
  them as **Key style**, each shown on a few of the profile's own keys, with a button that uses
  one in every profile. New profiles, and ones from the gallery, take the style of the one on show.
- How a level is drawn: `gauge = "ring"` on a key with a live level (volume, CPU, memory, GPU,
  temperatures and the like) draws it as a ring; the PC's loads and temperatures turn it amber
  when they're high and red near the top;
  `gauge = "graph"` draws the last 40 seconds of CPU, memory, GPU or disk as a line. A style draws
  rings when nothing is said. In Settings it's **Drawn as**, under the key's live reading.
- Looks that follow what's going on: `[[profiles.keys.looks]]` tables, each with a `when` (as
  for status lights) and any of `label`, `icon`, `image`, `color`, `text_color` and
  `icon_color`. While one holds the key takes on what it sets; the first that holds wins, and
  it lays over a toggle key's state. A `when` can also go by the app in front
  (`{ app = "chrome: YouTube" }`), the time of day (`{ time = "22:00-07:00" }`, over midnight if
  need be), a level (`{ cpu_over = 80 }`, `ram_over`, `gpu_over`, `cpu_temp_over`,
  `gpu_temp_over`, `battery_under`) or `"pinned"` (see below). A load counts as its mean over the
  last few readings, so a short spike doesn't make the key flicker.
- `[lighting]` sets the base, knob and slider LEDs (effect, color, brightness), for all
  profiles or per profile, with a color per knob if wanted. Profiles can use it to show which
  one is active. A profile's color with no effect of its own is a steady color. On Quit the
  LEDs go back to their own effect, as the screens go back to their logo.
- The **lights switch** is over every profile: On, Dim (a quarter of the brightness) or Off
  (status lights too). It's in the tray menu, at the top of Settings' Lighting, and a key action
  (`{ lights = "toggle" }`, `"cycle"`, `"on"`, `"dim"`, `"off"`). It never changes a profile's
  lighting, and MisterHUB remembers it across restarts. It covers the LEDs, not the screens.
- Status lights show what's going on, over the lighting: `[[status_lights]]` with
  `when = "mic_muted"` (or `muted`, `mic_in_use`, `camera_in_use`, `playing`,
  `timer_running`, `timer_done`, `always`, or any of those for key looks), the `lights` they take (`all`, `base`, `knobs`,
  `sliders`) and an `effect`, `color` and `brightness`. A brightness of `"volume"` or `"mic"`
  follows that level, so the base can dim with the volume. For each module the first that
  applies wins; when none does, the profile's lighting comes back. `mic_in_use` and
  `camera_in_use` are what Windows' own "in use" icon shows.
- A key scene: `scene` under a profile's `[profiles.keypad]` spreads one picture over all 15
  keys, behind their icons and labels; an animated GIF plays (thinned to 60 frames, each shown
  at least a tenth of a second). Keys with a picture, color, live reading or plugin of their
  own keep it. A moving scene sends the hub pictures all the time, so it costs more CPU than a
  still one. Settings › Keypad has it as **Key scene**.
- Solid colors and module details: a key or screen that's all one color goes to the hub as a
  color command, which is quicker than a picture. When MisterHUB takes the keypad or dial
  over it asks each for its firmware and screen size, logs them, and Settings › Advanced
  › Modules lists them (also the tooltip on each module's dot). A dial on firmware older than
  01.00.04.00 is flagged: it shows a garbled band across pictures.
- A screensaver: `[screensaver]` with `after` (minutes without a touch on the hub, 10 when
  left out) and `show`: `"dim"` (the default), `"off"`, `"clock"` (the time across the keys
  and on the dial) or `"picture"` (an `image` on the dial and spread across the keys; a GIF
  plays on both). `brightness` sets the screens' brightness meanwhile; with dim and off, the
  lights on the base, knobs and sliders dim or go out too. The touch that wakes the hub does
  nothing else; Settings (General) has it too.
- Profiles from Cooler Master's MasterHUB come over from **Add** in Settings: **Import
  profiles…** takes its exported `.mhz` files, and **Import from MasterHUB on this PC** takes
  the ones it keeps in `%APPDATA%\MasterHub`. Key pictures, shortcuts, links, apps, text,
  timers, multi-step keys, knobs, the dial, the wheels and the lighting come over; each extra
  keypad page or folder becomes a profile of its own, with keys that switch between them. What
  MisterHUB doesn't do (OBS, Discord, closing apps, lighting switches) is listed, and those
  keys are left empty. Pictures go in `imported\` beside the config.
- **Import profiles…** also takes Stream Deck profiles (`.streamDeckProfile`, from **Export**
  in the Stream Deck app). The 15-key Stream Deck's 5 × 3 keys match the keypad's; keys a
  larger Stream Deck has beyond those are left out. Pictures, titles (color and place),
  shortcuts, text, websites, programs, media keys, page keys, multi-actions and switches
  between the profiles you import come over, and each folder becomes a profile of its own with
  a Back key. So do the actions of plugins you've added to MisterHUB, with their settings, on
  keys, in multi-actions and on the Stream Deck + dials (the first on the dial, the others on
  the left, middle and right knobs). Other plugins' actions are listed as left out: add the
  plugin first, then import again.
- The hub and Settings show the same profile: picking, adding or importing one in Settings
  puts it on the hub (a new one once it's saved), and when the hub changes profile, Settings
  follows.
- **From the gallery…** in the same menu, or **Gallery** at the top of the action list, shows ready-made
  profiles in [MisterHUB-profiles](https://github.com/anglhuntr/MisterHUB-profiles) on GitHub,
  apps and games apart, each from A to Z in groups down the side. **Suggested**, where it opens
  if something in it is installed here, has those and the ones that need no app. A search looks through all
  of them, with the best match first. **Added** marks the ones you have a profile named after. Picking one
  shows its keys and everything it would do besides pressing keys (programs it starts, text it
  types), with anything risky in red, before **Add**. A profile it's built on comes too, if you
  don't have one by that name, and so do the sounds of a soundboard, into a folder of its own under
  `sounds` beside the config: only WAV and MP3 files that match the gallery's list. Pictures for
  keys never come from the gallery. The logo beside an app or game is its publisher's, loaded from
  where they show it (Steam, the Microsoft Store, the App Store, Wikimedia or GitHub) when you
  browse, and kept on this PC. **Untested** means its
  shortcuts come from the app's documentation and nobody has tried it with the app yet.
  Most are built on **Base** (the mic, volume, what's playing, the clock and speakers along
  the bottom row, with the dial, knobs and wheels), which MisterHUB has built in and adds with
  the first profile that needs it. Each is an ordinary profile once added, to change as you
  like. MISTERHUB_GALLERY set to a folder or URL browses another gallery instead.
- **Export** in the **⋯** menu writes a profile, or all of them, to a `.misterhub` file with
  their pictures, which **Import profiles…** reads on another PC.
- Settings keeps a copy of the config in `backups\` each day it saves a change (the newest
  30), and Settings › Advanced lists them to put one back.
- A profile can follow apps: `apps = ["obs64", "chrome: YouTube"]` makes it take over while
  OBS, or a Chrome window with YouTube in its title, is in front, and hands back when it isn't.
  Program names are the exe's, with or without `.exe`; case doesn't matter, and a title rule
  beats a plain one. Picking a profile by hand (tray, a key, settings) makes it the one to go
  back to, and it stays put until you change to another program. Each app belongs to one
  profile.
- `{ last_profile = true }` (**Back to the last profile**) goes to the profile that was on before
  this one, whatever brought this one up; pressed there, it comes back.
- To keep the hub on a profile whatever app is in front, pin it: the pin beside the profile's
  name in Settings, **Stay on this profile** in the tray menu, or a key with
  `{ pin = "toggle" }` (`"on"`, `"off"`), which has a green dot meanwhile. You can still pick
  another profile by hand. Beside the pin Settings says why the hub is on the profile it's on.
- A profile for a call app can stay on the hub for the whole call: `stay_in_calls = true` (in
  Settings, the profile's **During a call** switch) keeps it on while one of its apps uses the
  microphone or camera, as Windows' "in use" icon shows, whatever app you're in. It comes back
  by itself when a call starts, and the profiles follow the app in front again when it ends.
- `app_keys = { app = "zoom", keys = "alt+a" }` (**Shortcut in another app**) presses keys in one
  app while you're in another: MisterHUB brings its window forward for a moment, presses them,
  and puts your window back. With `stay_in_calls`, a call profile's mute and camera keys work
  from anywhere.
- `MisterHUB --config <file> --preview <folder>` renders every profile's key faces and screens to
  PNG files without touching the hardware.

## Settings window

A picture of your hub, as it's plugged together, and a panel beside it. The keys and the dial
show the very pictures MisterHUB sends to the hub, and the base, knobs and faders the lights they
have now, moving as their effect does. The panel has the settings of what's selected and, a tab
away, the list of ready-made actions and the PC's apps.

- Drag an action from the list onto a key, knob, wheel or the dial; while you drag, the places
  it fits are outlined. Or select a control and click an action. A key gets the action's
  title, icon and color too (Microphone on / off also turns red while the mic is muted).
  Actions marked ↻ turn on a knob, wheel or the dial; dimmed ones don't fit what's selected.
- The list's search knows everyday words too ("snip", "louder", "volume knob"). **Ctrl+F** goes
  to it.
- Drag a key onto another to swap them, or onto the panel to clear it. Hold it over a page's tab
  on the way to drop it on that page.
- Clicking a key, knob, wheel, fader or the dial opens its settings; an empty key opens the list,
  which stays for the next one. The panel shows what a press does first, then the title and where it
  goes, the icon and the background; hold and press twice, repeating while held, title size, pictures, toggle states, looks and plugins are under
  **More options**. Drag the panel's left edge to make it wider.
- The gear opens Settings (General, Profile, Lighting, Automatic, Connections, Phone & Screen,
  Plugins, Advanced, About) over the hub; **Find a setting** looks through all of them, and
  **Done** goes back. Colors are one click on a swatch, or any color from the
  rainbow swatch.
- **Language** (General › Appearance) sets the language of Settings, the tray menu and the words
  MisterHUB draws on the hub: like Windows, English, Español, Français, Deutsch, 日本語 or 简体中文
  (`language` in the config). The translations are machine-written until native speakers have
  checked them; see `crates/misterhub-daemon/src/i18n/README.md` to help. Your own profile names
  and key labels stay as you wrote them. The hub draws Chinese, Japanese and Korean letters with
  a Windows font that has them.
- The first time Settings opens, a short tour points out the hub, the action list, the panel,
  the modules' gears, profiles and Settings. **Show the tour again** is under About › Help and ideas.
- Click the light bulb on the base, the knobs or the faders for the LEDs. The **Profile** dropdown switches profiles; the ★ marks the one
MisterHUB starts in. Modules that aren't plugged in are hidden; **Show unplugged
modules** under the hub brings them back, dimmed, to set them up ahead. Point at a dimmed one to
see its name.

The board is laid out the way your modules sit on the base, turned the way they are turned, and
it follows along when you move one. Each connector on the base is a port of a USB hub inside it,
so the chain of hub ports down to a module says which connector it is on (`misterhub-cli list`
shows it as `slot=`). A module may hang over the base's edge, and is drawn that way. A module
that isn't plugged in takes its usual spot if that is free, or waits below the base.

**How it sits**, in the base's settings, says whether the hub lies flat or stands up, kept as
`orientation` in the config. The board turns to match, and MisterHUB turns the
pictures on the keys and the dial so they read upright on a standing hub. It's a choice rather
than read from the hub, as in the vendor app: the base has a tilt sensor, but on the base tested
it reported "flat" in every position.

Standing at an angle (on a stand, say), some bases send a tilt report twice a second for as long
as they stand there, with or without MisterHUB. Windows counts each one as someone using the PC,
so the monitors never turn off and it never sleeps; lying flat, the reports stop, and no command
stops them otherwise. MisterHUB notices and says so in the tray and across the top of Settings.
For a hub that stays on a stand, **Don't warn me again** on that message, or General › **Hub**,
turns the warning off (`tilt_warning = false` in the config).

On Windows, a small note near the bottom of the computer's screen shows the level a knob, wheel,
dial or fader just set, or which way one with a name of its own was turned ("Brush size →"). It
stays away while a game or a talk fills the screen. General › **Hub** › **Show on this PC's screen**
adds the profile that comes up, or turns it off (`notices = "all"` or `"off"`).

While the PC is locked (on Windows), the keys, knobs and dial do nothing, on the hub and on a phone: a key
pressed then shows that it didn't work. General › **Hub** › **Rest while the PC is locked** turns
that off (`rest_while_locked = false`), for a hub that should keep playing music or switching lights.

Settings is light or dark like Windows, or always one or the other (General › **Appearance**,
kept as `theme` in the config). Only the window changes: the picture of the hub stays black,
like the hub.

The slot table agrees with [HubDeck](https://github.com/Przemotar/hubdeck)'s, which was checked
on hardware, wherever the vendor app's own layout agrees with itself; HubDeck's notes on the
tilt switch and over-the-edge modules are where those two came from, and its per-app profiles,
hold and double-press actions, macros, live keys, per-app volume, local API and MCP server are
where ours came from.

- Keys: action, label, background and text color, picture. **Record** captures a shortcut.
  Right-click a key (or Ctrl+C / Ctrl+X / Ctrl+V, Ctrl+Shift+V for its look only, Delete) to
  copy it to another; drag one key onto another to swap them. A profile can copy every key
  from another profile.
- Dial, knobs and wheels: one action for both directions, or one for each; a press action.
- Faders: click one on the board to pick what it sets, a name and its LED color. The board's
  faders move with the real ones, and the panel says where the selected one stands.
- Press, hold and press-twice actions for keys, knobs and the dial; **Several steps** builds a
  macro. The hold and double-press times are under General.
- A key's face, or the dial's screen, can be a **Live reading** instead of a label or picture.
- Lighting: the hub on the left shows the lights as they'll be, and a click on its base, knobs or
  faders picks them. Beside it, the lights switch, then for every profile or one, for all LED
  modules or one kind: the effect (each with a small picture, which moves when you point at it;
  the pictures come close to what the hub does, not exactly), color and brightness. Looking at every profile's lighting while the profile
  on show has its own, Settings says so and offers to clear the profile's own.
- A key with both an icon and a title can show only one of them (**Show**), and its **Title** can
  go below the icon, above it, or over it at the top, middle or bottom.
- The Actions list has the PC's installed apps under **Apps**, by the names the Start menu gives
  them, with their own icons: one on a key opens it and shows its icon. The icon picker has an
  **Apps** tab too. A key keeps the app's name (`app_icon`) and an icon of its own: on a PC
  without the app, it shows that one. MisterHUB reads the apps when it starts and on every
  config reload, in the background. Game launchers' shortcuts (Steam's, for one) count as apps.
- **Ideas**, over the list, has ready-made sets of keys: music, calls, Teams, Zoom, OBS, focus
  time, the PC's readings, Windows shortcuts and more, and menus for the dial. One click puts a
  set on the page's empty keys, or on a new page when it doesn't fit, with keys there and back;
  one Undo takes it off. **Add** › **New profile from an idea…** makes a profile of it instead.
- **Apps** is a tab beside **Actions**: every installed app, searchable, to drag onto a key.
- **Edit**, over the list, changes it. The eye beside an action or app hides it from the list
  (nothing else changes: a key that opens it still does), and **Show all** brings them back.
  **Save selected as action** (or right-click a key, **Save as an action…**) keeps what a key,
  knob, wheel or the dial does as an action of your own, in **My actions** at the top; saving
  again under the same name replaces it. **Add a program…** on Apps adds one the Start menu
  doesn't have. All of this is kept in `[library]` in the config, never in a profile.
- A profile that follows an app shows that app's icon beside its name (in the Profile menu, the
  top bar and the gallery) where it's installed, and its own `icon` where it isn't. One that
  follows a page or window by its title (`chrome: YouTube`) shows its own `icon` if it has one.
- Profiles: the apps each follows, with the programs open now offered as suggestions.
- **Based on** (Profile settings) builds a profile on another: keys, knobs, wheels, dial and
  lighting it leaves empty come from that one, so shared keys (volume, mute, the clock) live in
  one place and every profile built on it follows when they change. Those keys show faded with
  a link mark; changing one makes it the profile's own, and **Use the key from …** puts the
  shared one back. Clearing a key keeps it empty. Exporting one profile writes in what it
  shares, so it works on its own.
- **Depends on the app** gives a key, knob or the dial a different action for each app in
  front, for a profile that follows several apps (Like is Alt+Shift+B in Spotify, something
  else in another player), with one for any other app.
- **Pages**: a profile can have up to 10 pages of keys. **+ Page** above the hub adds one, and
  its tabs switch between them (right-click a tab to name, move, copy or delete it). Put
  **Next page** (under Pages in the list) on a key, knob or the dial so the hub can turn them;
  knobs, wheels and the dial stay the same on every page. A profile built on one with pages
  fills each page from the base's page of the same number. Keypad pages imported from
  MasterHUB come over as pages; its folders still become profiles of their own.
- The **Profile** menu picks the profile to edit, which the hub shows too. The **⋯** button next
  to it renames, copies, exports or deletes that profile; **Add** makes a new one, picks an
  app's or a game's from the gallery, or imports them from a file or from MasterHUB.
- The keyboard reaches everything: Tab goes to the keys, knobs, wheels and the dial on the
  picture of the hub, Enter or Space picks one, the arrow keys move within menus, tabs and
  choices, and Esc lets go of what's selected or closes the settings pages.
- General: start-up profile, appearance and font, screensaver, press timing, weather.
- Lighting also has the status lights.
- Advanced: the switch for scripts and AI assistants, backups and the config file,
  with the line to paste for Claude Code or Claude Desktop.
- About: the version, where to report a problem, the license and thanks.
- Changes save themselves a moment after you make them, and the service applies them within a
  second, so the hub follows along as you edit (Ctrl+S saves at once). A change that isn't valid
  yet, or couldn't be saved, waits: a line at the top says which key or control it's about,
  **Show It** goes there, and it has a red outline on the picture of the hub. A **Save** button at
  the top tries again. Comments and
  layout in the file are kept, and the version before the first save is kept as `config.toml.bak`.
  Undo and redo with Ctrl+Z / Ctrl+Y; they save too.

It is the same exe (`MisterHUB --settings`) in a window of its own, so the hub keeps working
while it is open. It uses the WebView2 runtime that comes with Windows 10 and 11.

## The hub on screen and on phones

**Show the hub on screen** (the tray menu, or Settings › Phone & Screen) opens a small window
with the profile's keys, dial and knobs, and its wheels and faders where they do something. It
works beside a hub or without one: press the keys, drag round the dial or a knob to turn it (or
use the mouse wheel, the arrows beside it or the arrow keys), and tap it to press it. The
profile's name at the top switches profiles. The window stays on top and doesn't take the
keyboard, so a shortcut on a key still goes to the app you're in. It opens where it was last.

The same page works on a phone or tablet on the same network:

1. In Settings › Phone & Screen, turn **Phones and tablets** on. When Windows asks, allow
   MisterHUB on private networks.
2. Pick **Link a phone** and point the phone's camera at the code, or open the link by hand.
   The link works once, for 10 minutes.
3. Add the page to the phone's home screen to open it like an app. A phone stays linked until
   you remove it from the list; up to 12 screens can show the hub at once. A page that loses the
   computer dims and says so within a few seconds, and comes back by itself.

What to know before turning it on:

- A linked phone can do whatever your keys do. Phones prove who they are with a key of their
  own, which is never sent, and pages from other sites can't connect.
- On an iPhone or iPad the phone's key is part of the page's address, so that the page still works
  once it's on the home screen. Don't pass that address on: whoever has it, on your network, can
  use the hub as that phone until you remove it from the list.
- What's shown and pressed is encrypted, with new keys each time a phone connects, so others on
  the network can't read it or press keys. They can still tell that a phone is connected.
- The page itself loads without encryption, as a home network has nobody to vouch for an https
  address. Someone able to change the network's traffic could give the phone a page of their own.
  So use it on a network you trust, never on public Wi-Fi, and don't forward its port to the
  internet.
- With phones off, only this computer can reach the page.

In the config it's `[on_screen]` with `phones = true` and, if port 4748 is taken, another
`port`. The linked phones' keys are kept with the other secrets, not in the config.

## Scripts and AI assistants

With `[api] enabled = true` (Settings › Advanced), MisterHUB answers HTTP on `127.0.0.1` only,
port 4746 unless `port` says otherwise. Every request but one needs `Authorization: Bearer <token>`;
the token and port are in `api.json` beside the config, and the token stays the same across
restarts. Requests addressed to any other host name are refused, so web pages can't reach it.

| Request                | Body                                                         |
|------------------------|--------------------------------------------------------------|
| `GET /api/hello`       | (the only one that takes no token: see below)                |
| `GET /api/status`      | (active profile and why, profiles, app in front, modules, messages, what last didn't work) |
| `POST /api/profile`    | `{"name": "media"}`                                          |
| `POST /api/follow`     | `{"on": false}` (profiles that follow the app in front)      |
| `POST /api/press`      | `{"control": "key:3", "how": "hold"}`: what that control does |
| `POST /api/action`     | `{"action": {"media": "play_pause"}}`: any config action     |
| `POST /api/stop`       | (stops every macro that runs, or waits for its turn)         |
| `POST /api/message`    | `{"key": 3, "text": "Build done", "seconds": 10, "color": "#2E7D32"}`; `"text": ""` clears it |
| `GET /api/config`      | (the whole config as JSON)                                   |
| `PUT /api/config`      | `{"config": {...}}`: the whole config, changed; refused if invalid |

Controls are `key:0` to `key:14` (row by row from the top left), `dial`, and `knob:left`,
`knob:middle`, `knob:right`. Actions are written as in the config. A message covers a key for
that many seconds (0: until cleared), whatever profile is showing. A config sent with `PUT` is
saved the way the settings window saves, comments kept, and the hub follows at once.

`GET /api/hello?nonce=<16 to 64 hex digits>` lets a program check that it's MisterHUB on that port
before it sends the token: the answer's `proof` is the HMAC-SHA256, in hex and with the token as
its key, of `MisterHUB API <port> <nonce>`. `--mcp` and the Claude Code hook check it each time.

```powershell
$api = Get-Content "$env:APPDATA\MisterHUB\api.json" | ConvertFrom-Json
Invoke-RestMethod -Method Post "http://127.0.0.1:$($api.port)/api/message" `
  -Headers @{ Authorization = "Bearer $($api.token)" } -ContentType application/json `
  -Body '{"key": 0, "text": "Hello", "seconds": 5}'
```

`MisterHUB --mcp` is an [MCP](https://modelcontextprotocol.io) server on stdin/stdout that
passes its tools (`get_status`, `switch_profile`, `follow_apps`, `press`, `run_action`,
`stop_macros`, `show_message`, `get_config`, `set_config`) to the running MisterHUB through this API. To
connect Claude Code:

```powershell
claude mcp add --scope user misterhub -- "C:\path\to\MisterHUB.exe" --mcp
```

For Claude Desktop and other apps, add to `mcpServers` in their config:
`"misterhub": { "command": "C:\\path\\to\\MisterHUB.exe", "args": ["--mcp"] }`. Add
`"--config", "<file>"` when MisterHUB runs with one. Settings › Advanced shows both with this
PC's paths filled in. An assistant connected this way can do anything the settings window can,
including binding keys to programs; the server asks it to check with you before changing the
config or typing and starting things.

## Claude Code on the hub

Keys can show what your [Claude Code](https://claude.com/claude-code) sessions are doing: blue
while one works, amber when it needs you, green when it's done, red when something went wrong.

**To set it up,** open **Settings** › **Connections** › **Claude Code** and pick **Connect…**. It
shows the file it changes (`settings.json` in `~/.claude`, or in `CLAUDE_CONFIG_DIR`) and the
entries it adds: hooks that run `MisterHUB.exe --claude-hook` when a session starts, works, asks
or ends. The rest of the file stays as it is, with a copy beside it
(`settings.json.before-misterhub`). **Disconnect** takes the entries out, and so does uninstalling.
Then add keys from **Claude Code** in the list, or the **Claude Code sessions** idea.

- **Which session:** a key can follow a session by number (they count up from 1 as they start),
  by project folder, or whichever wants you most.
- **A press** brings the session's window to the front. With several terminal tabs in one window,
  it's the window that comes, not the tab.
- **Allow and Deny** are off until you turn on **Answer Claude from the hub**. Allow takes two
  presses: the first shows the project's folder and the request on the key, all of it, and the
  second allows it once. Only what a key can show in full can be allowed from it: commands, web
  searches and reading files, when short enough. For changes to files, web pages and anything
  longer, Allow brings the session's window to the front instead. Deny works for all of them. Claude
  Code asks in its own window too, and the first answer counts. If you answer there, the key stays
  amber until that step is done.
- **Looks and status lights** can go by it: *Claude needs you*, *is working*, *is done*.
- **What MisterHUB is told:** the session's id, its folder, the kind of event, and what a tool is
  about to do when Claude asks for permission. Your prompts and Claude's answers aren't passed
  on, and nothing leaves the PC. It arrives on the local API's port with the same token; with the
  API off, that port answers nothing else.

In a config: `show = "claude"`, `session = 1` or `session = "my-project"`, and
`action = { claude = "open" }`, `"allow"` or `"deny"`, with `[claude]` `enabled` and `answer`.

## Stream Deck plugins

- **Settings** › **Plugins** › **Browse plugins…** lists free, open-source plugins that were
  checked to start, draw their keys and take presses in MisterHUB on Windows. Ones made for a
  program or device say so when they weren't tried with it. The list is
  [`plugins.json`](https://github.com/anglhuntr/MisterHUB-profiles/blob/main/plugins.json) in the
  gallery's repository. It holds no plugins: each is downloaded from its author's releases on
  GitHub and added only if it's the very file that was checked, by its SHA-256. That shows the file
  wasn't changed, not that it's safe.
- An installed plugin on the list gets an **Update…** button once a newer version has been checked
  and listed. MisterHUB looks when you open the Plugins page, and nothing updates by itself.
- Any other plugin goes in with **Add from a file…** (a `.streamDeckPlugin` file).
- Plugins live in `Plugins` beside the config, their settings in `plugin-settings.json`, and
  what each one writes to its log in `%LOCALAPPDATA%\MisterHUB\plugins`.
- Plugins written in JavaScript need Node.js 20 or newer. MisterHUB uses the one on `PATH`, or
  fetches the official Node.js for Windows from nodejs.org when you ask (Plugins > Get Node.js),
  checks it against the published checksums, and keeps only `node.exe` in
  `%LOCALAPPDATA%\MisterHUB\node`. The checksum list must carry a valid signature by one of
  the Node.js releasers' keys, which are built into MisterHUB, so a tampered nodejs.org
  can't slip in another program. If Node.js adds a releaser, a newer MisterHUB knows their key.
- Plugins are programs and run as you: add only ones you trust. Each one is stopped with
  MisterHUB, and restarted (up to three times a minute) if it stops by itself.
- Older plugins that run as a web page (`CodePath` of an `.html` file) run in a hidden
  WebView2 window, which sees only that plugin's own files. It can reach any address on the
  network and read the answer, as plugins that are programs can.
- A plugin's action can also run as a step, a hold, a line of the dial's menu or anywhere else
  an action goes: pick **Plugin action**. An action with two states, such as muted and not, can
  be set to one of them. The plugin is told it's in a multi-action, and doesn't draw there.
- Some plugins switch to profiles of their own. **Settings** › **Plugins** lists them, with a
  button to add them; until then the switch does nothing. Going back returns to the profile
  that was open, and changing the profile yourself in between cancels that.
- Not supported: protected plugins from Elgato's Marketplace (encrypted for Elgato's app), and
  the touch strip's taps and swipes. MisterHUB shows itself to plugins as a Stream Deck + in
  Stream Deck 7.1, so plugins that check for those work.

In a config, a plugin action is `plugin = { action = "<action UUID>", id = "<any id>" }` on a
key, the dial or a knob, in place of what it would otherwise do; the id ties the control to
its saved settings and must not repeat within a profile. As an action it's
`{ plugin = { action = "<action UUID>", id = "<any id>", state = 1 } }`, where `state` (0 or 1,
and so on) is the one to set it to, and can be left out.

`examples/plugins` has a small test plugin (a counter and a toggle for keys, and a level for
the dial and knobs) written in Rust. `examples\plugins\pack.ps1` builds it and packs
`io.misterhub.test.streamDeckPlugin` to add.