# MasterHUB — interoperability notes (from MasterHUB-Setup 1.0.0.112)

Static analysis only (installer unpacking, Electron sources, Ghidra 12.2 headless decompilation
of the SDK DLLs). Nothing from the vendor package was executed. These notes describe
facts about the device interface, written in our own words, as the basis for a clean-room Rust
implementation. Do not copy vendor code or assets into the open-source project.

## 1. Software architecture (what we're replacing)

| Piece | What it is | Matters for us? |
|---|---|---|
| `MasterHUB-Setup.exe` | WiX Burn bundle (.NET setup UI) → `MHSetup.msi` + 4 cabs | No |
| `MasterHUB.exe` + `resources/app.asar` | **Electron** app. Vue 2 renderer (source maps shipped) + webpack'd main process `background.js` | Yes: logic, image formats, input decoding |
| `resources/build/Release/stackaddon.node` | N-API addon. Thin wrapper over the vendor SDK DLLs + a Win32 low-level keyboard hook (`SetWindowsHookExA`) for macro recording | Yes: it's the JS→DLL bridge |
| `CoolTEK_SDK_CM_*.dll` | One native SDK DLL per module family. **All use statically-linked hidapi** (Windows HID, `HidD_SetFeature`, `WriteFile`/`ReadFile`). Built as **unoptimized MSVC Debug** builds (Qt 5.12 toolchain), so they're easy to disassemble | **Yes: the wire protocol lives here** |
| `daemon/MHDaemon.exe` | Separate Electron process. Reads CPU/GPU temp and usage through CPUID SDK (`cpuidsdk64.dll`) and serves it over socket.io on `localhost:3636` | Optional. Only feeds the "CPU temp" LCD widgets; replaceable with `sysinfo`/`nvml-wrapper` crates |
| `worker/MasterCtrl.js`, `MCSDK.dll`, `mosquitto.dll` | Integration with Cooler Master's MasterCTRL (lighting/cooling profiles over MQTT) | Out of scope initially |
| `nircmd.exe`, `adjust_app_volume.exe`, `get_audio_output_app.exe` | Helpers for per-app volume | Replace with Windows Core Audio via the `windows` crate |
| OBS / Streamlabs / Twitch / Discord plugins | Pure JS (WebSocket/RPC/HTTP) | Re-implement later as action plugins |

## 2. USB topology

The **base is a USB hub**, and **every snap-on module is its own USB HID device** behind it.
The app associates modules with a base by walking USB port numbers (`portNumbers`) under the hub.

| Model code | Module (UI name) | VID | PID (normal) | PID (alt, likely bootloader) | SDK family |
|---|---|---|---|---|---|
| — (hub) | Base hub | `0x067B` (Prolific) | `0x2586` | — | none (just a hub) |
| `m0x64` | BaseBoard MCU (LED ring, orientation sensor) | `0x2516` | `0x9999` | `0x01F6` | M0 |
| `m4315` | 15 Keys Control Pad (LCD keys) | `0x2516` | `0x9997` | `0x01FE` | M4315 (Nuvoton N9H20) |
| `m131` | 1.3" Dial Encoder (round LCD) | `0x2516` | `0x9994` | `0x0206` | M131E |
| `m003` | 3 x Knobs Module | `0x2516` | `0x9996` | `0x0202` | M0 |
| `m002` | Scrolling Wheel (roller) | `0x2516` | `0x9995` | `0x0204` | M0 |
| `m005s` | Slider (5 sliders) | `0x2516` | `0x9991` | `0x0200` | M0 |
| `m3704` | (3 image buttons, 152×152) | `0x2516` | `0x9989` | — | M3704 |
| `m4300` | (480×272 screen) | `0x2516` | `0x9998` | — | M4300 |
| `m4600` | (800×320 screen) | `0x2516` | `0x9993` | — | M4600 |
| `m5000` | (800×480 screen) | `0x2516` | `0x9992` | — | M5000 |

Modules are identified by the USB serial-number string, and every SDK call takes the serial.
`m3704/m4300/m4600/m5000` are supported by the same app but don't appear in the MasterHUB
module UI. They are probably other or unreleased products. **Need: which modules you own.**

## 3. Output side (what the host sends)

All images are sent as **JPEG byte streams**: the module firmware decodes JPEG itself.

| Target | Size | Notes |
|---|---|---|
| 15-key pad, per key | 72×72 JPEG, quality ≈60 | `Display_Picture_On_Button(btnId, jpeg, len, serial)` |
| 15-key pad, solid key colour | r,g,b | `Display_Color_On_Button(btnId, r, g, b, serial)` |
| 15-key pad, full screen | 480×272 JPEG | `Display_Picture_On_Screen` (keys sit on one panel) |
| Dial encoder LCD | 240×240 JPEG | `Display_Picture_On_Screen_CM_M131E(jpeg, len, serial)` |
| M3704 buttons | 152×152 JPEG, rotated 270°, button index reversed (`3 - id`) | |
| M4300 screen | 480×272 JPEG, flipped H+V | |
| M4600 / M5000 | 800×320 / 800×480 JPEG | |
| LCD backlight | 0–100 | `Adjust_Backlight_*` (keypad + dial) |
| M0 family LEDs (base/knob/slider) | mode, colour, brightness, speed | `Adjust_LED_{Mode,Color,Brightness,Speed}_CM_M0` |
| "SW mode" | bool | `Set_Sw_Mode_*`: host-controlled vs standalone. The app enables it right after connect |
| Firmware | `.sys` blobs downloaded from CM | `Update_FW_*`. **Don't implement early. Bricking risk.** |

GIFs on keys and the dial are animated **host-side**: frames are pushed as successive JPEGs (`gifsicle.exe` splits them).

## 4. Input side (what the host reads)

The app polls every module about every 20 ms with `Check_IO_Status_*(buf[256], 0, serial)`.
Return codes: `0` = data, `2` = nothing new, `7` = device gone, `8` = needs reconnect.
The SDK hands the UI the **payload** of the raw input report, i.e. raw bytes from offset 4 on
(see §5), so `buf[n]` below = raw report byte `4 + n`. Layouts as the UI interprets them:

- **15-key pad (m4315):** `buf[2 + i]` = 1 pressed / 0 released for key `i` (0..14). Actions fire on release.
- **Dial encoder (m131):** `buf[0]` = event type, `buf[2]` = value.
  - press: `(buf[0]==4 && buf[2]==1)`; release: `(buf[0] in {1,4} && buf[2]==0)`. A press held ≥600 ms counts as a long press (timed host-side).
  - rotate right: `buf[0] in {0,3} && buf[2]==0`; rotate left: `buf[0] in {0,3} && buf[2]==1`
- **3 knobs (m003):** `buf[0]==3` → button event, `buf[2..=4]==1` means knob B/R/G pressed.
  Otherwise rotation: `buf[2..=4]` per knob, `0` = left, `1` = right, other = no change.
- **Scrolling wheel (m002):** `buf[2]` right wheel, `buf[3]` left wheel. `1` = down, other = up, `255` = no event.
- **Sliders (m005s):** `buf[2..=6]` = five slider positions (0–100).
- **Base (m0x64):** `buf[0]==1` → horizontal, else vertical (orientation sensor).

## 5. Wire format (from Ghidra 12.2 static analysis of the SDK DLLs)

Full per-command detail, with CONFIRMED/INFERRED tags and the vendor function address each
claim came from, is in [specs/M0.md](specs/M0.md), [specs/M131E.md](specs/M131E.md) and
[specs/M4315.md](specs/M4315.md). Key points were re-checked by hand against the decompiled code.

**Common to all modules**
- Device is opened by VID + PID + exact serial string; first matching HID interface, no usage filter.
  The vendor tries the low PID (`0x01FE`, `0x0206`, `0x0202`…) first, then the `0x99xx` one.
- Every multi-byte field is little-endian. The vendor SDK never clears its buffers;
  we always send zero padding.
- No checksums, acks or delays on normal commands. Each write has a 1 s timeout.

| Report | Direction | Use |
|---|---|---|
| `0x01` | input | events: `[01, tag, len u16, payload…]`. Payload goes to the decoders in §4 |
| `0x02` | output, full output-report length | commands (M0) and image/bulk streams (all) |
| `0x03` | SET_FEATURE, 32 bytes | small set-commands on LCD modules: `[03, op, args…]` |
| query ID | GET_FEATURE, 32 bytes | the report ID *is* the query; reply `[id, len, payload…]` |

**M0 family (base, knobs, roller, sliders).** Input tags: `0x2A` modules, `0x2B` base.
Commands are output reports:
`02 2C tgt idx mode(0-9) 0` LED mode · `02 2D tgt idx R G B 0` LED colour ·
`02 2E tgt idx level` brightness · `02 30 speed(0-100)` speed.
`tgt`: 0 base (idx 0), 1 sliders (idx 0-4), 2 knobs (idx 0-2); idx `0xFF` = all.
Queries: `0x2E` firmware (version string at bytes 6-16), `0x31` device info, `0x33` sliders, `0x35` orientation.

**LCD modules.**

| | 15-key pad (M4315) | Dial (M131E) |
|---|---|---|
| input tag | `0x34` | `0x44` |
| backlight 0-100 (feature 03) | `34` | `44` |
| host mode on/off (feature 03) | `3A` | `49` |
| solid screen colour (feature 03) | `36 r g b` | `46 r g b` |
| solid key colour (feature 03) | `37 key r g b` | — |
| full-screen image stream (output 02) | `35` | `45` |
| per-key image stream (output 02) | `36` | — |
| firmware-info query | `0x38` | `0x48` |

Image stream, one output report per chunk:
`[02, op, seq u16, chunk_len u16, slot, last, data…]`, data up to *(output length − 8)* bytes,
`slot` = key index (per-key) or 0, `last` = 1 on the final packet. No header packet, no total
length, no checksum, no ack. **The JPEG must be JFIF** (`FF D8 FF E0`): Exif (`FF E1`) is
rejected by the vendor SDK, and likely by the firmware too.

**Not implemented on purpose:** firmware update (`02 2A` M0, `02 34` keypad, `02 44` dial),
animation/boot-logo upload, serial-number writes, factory/test commands. They can brick a module.

## 5b. Verified on real hardware (2026-12-16)

Unit: base + 15-key pad + dial + 3 knobs + scroll wheel, all on the **low PIDs**
(`01F6`, `01FE`, `0206`, `0202`, `0204`). One HID interface each, usage `000C:0001`.
Product strings describe the module and its footprint, e.g. `15xKey w/ IPS, 4x3`.

- Report sizes from the descriptors: input `0x01` = 64 B everywhere; output `0x02` = **320 B**
  on keypad/dial (image chunk 312 B) and 64 B on M0 modules; every feature report 32 B.
- M0 modules answer every query. Firmware info `0x2D/0x2E/0x2F` = 4-byte value + version
  string (type 0 looks like the bootloader, `01.00.00.00`; types 1/2 the app, e.g. `01.00.05.00`).
  `0x32` brightness per LED (`[n, v0..]`), `0x34` mode per LED (all `09` out of the box),
  `0x35` base orientation (`01` = horizontal), `0x30` serial string.
- **M0 writes work:** `02 2E` brightness changed and read back (all → 30, then knob 1 → 50).
- M0 input payloads: wheel `[00, 02, right, left]`, knobs `[00, 03, k0, k1, k2]`; per-control
  `00`/`01` = direction, `FF` = no change. The base streams `[01]` (orientation) continuously.
- Keypad device info `0x3B`: `[0B, 14, rows=3, cols=5, keys=15, w=480 u16, h=272 u16, 01, kw=72, kh=72]`.
  Dial `0x4B`: `[0B, 14, 0, 0, 0, w=240, h=240, 01, 240, 240]`.
- **Keypad and dial ignore host commands** (host mode, backlight, key colour, images: all
  accepted by USB, no visible effect) and return **zero-length replies** to every query except
  device info, with both hidapi backends and within a single open session. They keep showing
  their stored logo/icons and sent no input reports. Cause unknown → needs a USB capture of
  the vendor app driving these modules.
- Ruled out: the vendor connect path does exactly what we do (open by VID/PID/serial, read
  `0x3B`, send `Set_Sw_Mode` = `03 3A 01`, then poll input report 1). Each module exposes a single
  HID collection, so there is no second device path to pick. The vendor's own firmware and
  backlight queries plain-GET the same report IDs and treat anything but a full reply as error 3,
  so **the vendor SDK would fail the same way** against these modules in their current state.

## 5c. USB capture of the vendor app (USBPcap + Wireshark 5.0.0, 2026-12-16)

The keypad/dial problem above is solved: **the modules ignore host commands until host mode is
entered**, and the vendor app enters it differently from what static analysis suggested.

- Keypad connect: read `0x3B` → `03 3A 00` (host mode off) → `03 37 k 00 00 00` for every key →
  `03 3A 01` (host mode on). Dial connect: `03 49 01`, sent twice. On quit the app sends
  host mode off (from `background.js`), and the modules go back to their stored logo/icons.
- After the vendor app had run once and quit, our own `03 3A 01` / `03 49 01` worked and the test
  pattern appeared. MisterHUB now always sends off → on when enabling (`Module::set_host_mode`), and
  that is **confirmed from a fresh plug-in** with the vendor app not running: both screens took
  the test pattern and key 4 turned green. A lone "on" after power-up had been ignored.
- Replugging a module resets it to standalone mode; host mode must be sent again.
- Image packets in the capture match our encoder exactly: `02 op seq16 len16 slot last data`, 312-byte
  chunks, JFIF data, no ack. Keys use op `36` with slot = key index. For full-screen images
  (`35` keypad, `45` dial) **byte 6 is not written by the SDK** and carries stale buffer contents
  (`F0`, `30`); the firmware ignores it, so MisterHUB sends 0.
- The bytes after a feature command's arguments are also stale buffer contents in the vendor
  traffic (pieces of the `0x3B`/`0x4B` reply). The firmware ignores them; MisterHUB zero-fills.
- Input only flows in host mode. Keypad: `01 34 11 00 | 02 0F k0..k14` (1 = held). Dial:
  `01 44 03 00 | 03 01 d` = turn (d = 0/1 direction), `04 01 p` = button (1 down, 0 up).
- Confirmed with MisterHUB on the hardware: images are upright and unmirrored on both screens;
  keys are numbered row-major from the top-left (top-left 0, top-right 4, bottom-left 10, 5 per
  row); dial turn `d = 0` is clockwise (right), `1` anticlockwise.
- Knob buttons: `[03, 03, b0, b1, b2]` with 1 = pressed; an all-zero report is the release.
  Knob turns: `[00, 03, k0, k1, k2]`, `FF` = that knob did not move. Which physical knob is
  index 0 is not yet confirmed.
- The app animates the dial by streaming whole JPEG frames continuously (188 frames in ~4 min).
- Brightness in the app's slider maps directly to `03 34 nn` / `03 44 nn`, 0..100 in steps of 5.
- No firmware traffic (`02 34`, `02 44`, `02 2A`) appeared; the modules' firmware was not changed.

## 6. Still open (needs the hardware)

Resolved on hardware: report lengths (§5b), key numbering (row-major from top-left), image
pacing (none needed: a whole image goes out back to back), host mode (required, off → on; §5c).

Also confirmed by eye: key colours are **R, G, B** in that order (`FF0000` → red, `0000FF` → blue);
LCD backlight `03 34 nn` / `03 44 nn` dims both screens; knob LED / input **index 0 is the
left knob** (only LED 0 lit → left knob lit).

Knob turns: `1` = clockwise, `0` = anticlockwise. Knob input indexes are **not left to right**:
0 = left, 2 = middle, 1 = right (all confirmed). Scroll wheels: index 0 = right wheel,
1 = left; `01` = rolled toward the user (confirmed with MisterHUB).
Knob LEDs use the same numbering as knob input: 0 = left, 1 = right, 2 = middle (confirmed:
red/green/blue on 0/1/2 → left red, right green, middle blue).

M0 LEDs, confirmed by eye on the knob module and the base:

- Colour `02 2D` is **R, G, B** on both. Mode `02 2C` changes the effect (1 = steady colour,
  2 = breathing in the set colour, 0 = off).
- `ledIndex` `0xFF` addresses all three knob LEDs at once (colour and mode). The base takes
  type 0, index 0.
- Effect numbers, from the vendor UI's effect list (`lighting_effect.*`): 0 off, 1 static,
  2 breathing, 3 strobe, 4 spring (commented out in the UI), 5 cycling, 6 random, 7 wave,
  8 water, 9 rainbow. Knobs ship in 9. The UI offers a colour for 1–4 only.
- With the persist byte 0 (as the vendor app sends it), settings last until the module is
  unplugged; replugging brings back the stored effect (confirmed: rainbow again).
- GET_FEATURE `0x32` (brightness, `[32, n, v0..]`) follows `02 2E`. GET_FEATURE `0x34`
  (mode, `[34, n, m0..]`) does **not** follow `02 2C`: it keeps reporting the stored
  power-up effect (`09` here while the LEDs showed static). MisterHUB reads both before it
  first changes a module's LEDs and sets them back when it stops.

1. Meaning of payload bytes the UI ignores (mode byte 5, colour byte 7 on the wire).
2. LCD query reports other than device info (`0x37`-`0x3E`, `0x47`-`0x4E`) return 0 bytes;
   whether they answer in host mode is untested.
3. Whether the slider module's `0x33` query answers in every state (MisterHUB doesn't use it:
   the input report gives every position).

Slider module (`m005s`, tried on MisterHUB by its owner, 2026-12-17): input `buf[2..=6]`
are the five positions left to right, 0 at the bottom to 100 at the top. It reports all five
together while one moves, and once on its own when attached; nothing while left alone. LED
target 1, index 0-4 in the same order (confirmed: a colour on index 0 lights the left slider).

## 7. Rust stack (implemented in this repo)

- `misterhub-proto`: model table, packet encoders, input decoders, HID descriptor parser (no I/O)
- `misterhub-device`: `hidapi` (windows-native backend), `image` for resize + JFIF encoding
- `MisterHUB.exe`: background service (TOML profiles, actions, key labels, live volume dial,
  tray icon, config reload, start with Windows)
- `misterhub-cli`: `list`, `info`, `watch` (survives unplug/replug), `dump`, `probe`, `pattern`,
  `host-mode`, `backlight`, `key-image`, `key-color`, `screen-image`, `led-color`,
  `led-brightness`, `led-mode`
- Next: hub-port grouping (`nusb`), action engine (`enigo`, Windows Core Audio), UI (`egui` or `slint`) + `tray-icon`
