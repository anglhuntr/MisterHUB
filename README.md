# modhub

Open-source, native Rust control software for the Cooler Master MasterHUB modular control hub,
whose vendor software is no longer maintained. Not affiliated with or endorsed by Cooler Master.

This is an independent interoperability implementation written from the protocol notes in
[`docs/`](docs/protocol.md). It contains no vendor code or assets.

## Status

| Area | State |
|---|---|
| Module detection, hot-plug | done, tested on hardware |
| Input events | keys, dial, knobs, wheels, orientation tested on hardware; sliders untested (no module) |
| Host mode, key / screen images, key colour, backlight | tested on hardware, including from a fresh plug-in |
| Background service `modhubd`: profiles, key labels, actions, live volume dial | tested on hardware |
| Base / knob / slider LEDs | knob brightness tested by read-back; colour and mode untested |
| Tray icon, settings window, autostart, installer | not started |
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

Quit the vendor MasterHUB app first (including its tray icon): it takes the screens back.

```powershell
modhubd --config examples\config.toml
```

Without `--config` it reads `%APPDATA%\modhub\config.toml`. [`examples/config.toml`](examples/config.toml)
documents every option. Press Ctrl+C to stop: the screens go back to their stored logo.

- Keys are numbered 0..14 row by row from the top-left; knobs are `left`, `middle`, `right`;
  wheels are `left`, `right`. Turn bindings follow the direction for `volume` and `scroll`, or take
  separate `clockwise` / `anticlockwise` actions.
- Actions: key combinations, typed text, media keys, exact master volume steps, scrolling,
  starting programs, switching profiles.
- The dial can show a live master-volume ring (`screen = "volume"`), kept in step with changes
  made anywhere in Windows.
- `modhubd --config <file> --preview <folder>` renders every profile's key faces and screens to
  PNG files without touching the hardware.

## Command-line tool

For poking at the hardware directly (close `modhubd` and the vendor app first):

```powershell
cargo run -p modhub-cli -- list
cargo run -p modhub-cli -- watch --raw
cargo run -p modhub-cli -- host-mode keypad true
cargo run -p modhub-cli -- backlight keypad 60
cargo run -p modhub-cli -- key-color 0 FF0000
cargo run -p modhub-cli -- key-image 0 some-picture.png
cargo run -p modhub-cli -- screen-image dial some-picture.png
cargo run -p modhub-cli -- led-brightness knobs 255 100
```

## Layout

- `crates/modhub-proto`: device table, packet encoders/decoders, HID descriptor parser. Pure, unit-tested.
- `crates/modhub-device`: `hidapi` I/O and image preparation.
- `crates/modhub-cli`: the `modhub` command-line tool.
- `crates/modhub-daemon`: `modhubd`, the background service (config, actions, rendering, Core Audio volume).

## Licence

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT licence](LICENSE-MIT), at
your option. Unless you state otherwise, any contribution you submit for inclusion in this work,
as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms.
