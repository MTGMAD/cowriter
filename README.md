# Cowriter

Free, open-source AI autocomplete for any app. Cowriter suggests the rest of your
sentence as you type, in grey at the caret. Press **Tab** to take the next word.
No account, no subscription, no daily limit, and your text never leaves your computer.

> Status: early prototype. macOS (Apple Silicon) and Linux with GNOME (Wayland or X11) work; Windows is next.

## How it works

1. Cowriter reads the text before your caret through the operating system's
   accessibility API (it skips password fields and password managers).
2. When you pause, it asks a small language model running on your own machine
   to continue the sentence.
3. The suggestion appears in a click-through overlay at the caret. Tab types the
   next word, Shift+Tab types all of it, Esc hides it, and typing on just updates it.

## Keys

| Key | Does |
| --- | --- |
| Tab | Accept the next word |
| Shift+Tab | Accept the whole suggestion |
| Esc | Dismiss |
| Keep typing | The suggestion follows along, or goes away if you type something else |

## Try it on macOS

Cowriter is self-contained: the language model runs inside the app (llama.cpp on
the Apple Silicon GPU), so there is nothing else to install. On first run it
downloads its model once (1.1 GB, Qwen3 1.7B Base, Apache-2.0) and checks it.

To build it you need Rust (`curl https://sh.rustup.rs -sSf | sh`) and CMake
(`brew install cmake`):

```sh
git clone https://github.com/MTGMAD/cowriter && cd cowriter
cargo run --release
```

### As a Mac app (recommended)

```sh
./scripts/make-mac-app.sh
open ~/Applications/Cowriter.app
```

Cowriter then lives in the menu bar (a text-cursor icon, with Quit). Grant the
permissions below to **Cowriter** itself, so Terminal keeps no extra access.
Logs go to `~/Library/Logs/Cowriter/cowriter.log`.

### Permissions

Cowriter needs two permissions, for Cowriter.app (or for Terminal if you use `cargo run`):

- **macOS 27.3 and later:** System Settings > Privacy & Security > **System & App Protection Override**, click **+** and add Cowriter.
  (The Accessibility page there is now only for screen readers.)
- **Older macOS:** System Settings > Privacy & Security > **Accessibility**, turn on Cowriter.
- **Input Monitoring:** System Settings > Privacy & Security > Input Monitoring, turn on Cowriter if it is listed.

Then open Cowriter again.

Use `RUST_LOG=cowriter=debug,cowriter_llm=debug cargo run --release` to see each request and reply.

## Try it on Ubuntu (GNOME, Wayland or X11)

On Wayland no app may read another app's text, but an input method may. So on Linux
Cowriter is an IBus input source: GNOME sends it every key and the text around the
cursor, and it shows the suggestion inline, after the cursor.

```sh
git clone https://github.com/MTGMAD/cowriter.git ~/cowriter && ~/cowriter/scripts/install-linux.sh
```

Then pick **Cowriter** from the keyboard menu in the top bar (or press Super+Space)
and type in any app. It keeps your keyboard layout. To update, run
`cd ~/cowriter && git pull && ./scripts/install-linux.sh` again.

Notes: the suggestion shows as the app's "preedit" text, which most GTK apps draw
grey and some draw underlined. Apps that don't tell input methods the text around
the cursor (some Electron apps, older Qt apps) get no suggestions. Logs are in
`~/.local/share/cowriter/logs/cowriter.log`.

## Settings

The first run writes a config file to
`~/Library/Application Support/cowriter/config.toml` (macOS),
`%APPDATA%\cowriter\config.toml` (Windows) or `~/.config/cowriter/config.toml` (Linux).
See [config.example.toml](config.example.toml) for every option: the lighter
built-in model (640 MB, for older Macs or battery), per-app on/off rules, and,
if you want, using a model server you already run (Ollama, LM Studio) instead.

Code editors and terminals are off by default; password managers are always off.

To match how you write, Cowriter keeps the last ~2,000 characters you typed in other
fields in `~/Library/Application Support/cowriter/style.txt` (readable only by you, never
sent anywhere). Delete that file to reset it, or set `learn_style = false` to turn it off.

## Roadmap

- [x] macOS prototype: suggestions, Tab / Shift+Tab / Esc, per-app rules, password-field skip
- [x] Built-in model (llama.cpp), so nothing else needs installing
- [ ] Settings window and menu-bar icon (Tauri)
- [ ] Windows (UI Automation, keyboard hook, overlay)
- [x] Linux on GNOME, Wayland or X11 (IBus input engine)
- [ ] Linux on KDE and other desktops
- [ ] Typo fixes, number-key word alternatives, emoji shortcodes
- [x] Learns your writing style from a private sample on your machine (`style.txt` in the app data folder; encryption next)
- [ ] Battery mode, terminal and coding-agent support, more languages

## Layout

| Path | What |
| --- | --- |
| `crates/core` | Config, prompt building, cleaning model replies, suggestion state |
| `crates/llm` | Built-in model (llama.cpp) and its download; optional Ollama / OpenAI-compatible servers |
| `crates/app` | The `cowriter` binary: engine plus one OS layer per platform |

## License

[GPL-3.0-or-later](LICENSE). Cowriter is an independent project written from scratch.
