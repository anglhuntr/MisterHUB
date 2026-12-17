# MisterHUB's languages

MisterHUB is written in English. Each file here gives one other language's words for the
Settings window, the tray menu and the few words MisterHUB draws on the hub itself (VOL, MUTED,
CPU TEMP and so on). Names and labels people write themselves are never translated.

| File | Language | Checked by a native speaker |
| --- | --- | --- |
| `es.json` | Español | Not yet |
| `fr.json` | Français | Not yet |
| `de.json` | Deutsch | Not yet |
| `ja.json` | 日本語 | Not yet |
| `zh-Hans.json` | 简体中文 | Not yet |

**All of them are machine-written.** They need a native speaker to read them through. If you
speak one of these languages, corrections are very welcome: open an issue or a pull request.

## How a file works

```json
{
  "language": "de",
  "name": "Deutsch",
  "machine": true,
  "strings": {
    "Next track": "Nächster Titel",
    "Delete “{0}”…": "„{0}“ löschen…"
  }
}
```

- Each key is the English text exactly as MisterHUB shows it. Don't change the keys.
- `{0}`, `{1}`… are the parts filled in when the text is shown: a name, a number or another
  piece of text. Keep every one, in the place your language needs it.
- Hub captions in capitals go on 72-pixel keys: keep them short.
- Text missing from a file, or left empty, is shown in English.
- Once a native speaker has read a file through, set `"machine": false`. Settings then stops
  saying that the language is machine-translated.

`cargo test` checks that every file reads and that each translation keeps its `{0}`-style parts.

## Adding a language

Copy a file, change `language` and `name`, translate the strings, and add the file to
`LANGUAGES` in `src/i18n.rs`. Settings lists it from there.
