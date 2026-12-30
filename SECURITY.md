# Security

## Reporting a problem

Please report security problems privately, not in a public issue: on the repository's
**Security** tab, click **Report a vulnerability**
([direct link](https://github.com/anglhuntr/MisterHUB/security/advisories/new)). Only the
maintainer sees the report.

Say what's wrong, which version and system you saw it on, and how to make it happen. A proof of
concept helps, but isn't needed.

MisterHUB is looked after by one person in their spare time. You'll get an answer as soon as
they can, and a fixed release once the fix is ready. You'll be credited in the advisory unless
you'd rather not be.

## Versions that get fixes

Only the newest release. MisterHUB checks for updates once a day and offers the new one.

## What counts

Anything that lets someone other than you make MisterHUB do something, read something or run
something. For example:

- the local API (`127.0.0.1` only, a bearer token on every request but `/api/hello`) answering without the
  token, or answering another computer;
- a web page you visit reaching Settings or the API;
- a profile from the gallery or an imported file running code or reading files beyond what its
  actions say;
- the update check, the Node.js download or the plugin catalog accepting a file that isn't the
  real one;
- a key allowing something Claude Code asked without showing it first, or a program without the
  token answering for you;
- the OBS password or the Home Assistant token being saved or sent in the clear;
- MisterHUB sending the hub a command that could damage it.

## What doesn't

- **Plugins you add.** A Stream Deck plugin runs as a program on your PC, with your rights,
  much as it would under the Stream Deck app. Problems in a plugin go to its author. That goes
  for the ones in the plugin catalog too: they were checked to run, not audited.
- **Someone already signed in to your Windows account.** They can change the config, which is
  plain text in `%APPDATA%\MisterHUB`, and do anything MisterHUB can.
- **Unsigned builds.** The releases aren't code-signed yet; the SHA-256 checksums are published
  with each release.
- **Problems in the hub's own firmware.** MisterHUB never updates or writes it; those are
  Cooler Master's.
