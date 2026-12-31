# Uni-Recorder

English | [简体中文](README_cn.md)

Desktop operation recorder. It records clicks, typing, and scrolls, binds each action to the accessibility element under the pointer (or the focused field for typing), and exports a step log an AI can turn into an automation script.

This is a native desktop application, not a website.

## What it records

1. `Alt+R` starts recording. The companion follows the pointer, the element under the pointer gets a thin highlight, and a compact chip shows the recording state and step count.
2. Ordinary work is recorded automatically. No extra shortcut is required for clicks, typing, or scrolls.
3. Hover an element and press `Alt+E` to annotate it. The companion sits on the left and a compact input opens immediately to its right, with a sunken idle fill, a brighter focused fill, and a clear focus border. The hovered element stays locked if the mouse moves away.
4. Type a note and press Enter, or speak. A spoken note is saved after a pause. There is no second confirm shortcut.
5. If the annotation shortcut is used and nothing is entered, the element is stored as a marker (`this matters`).
6. `Alt+R` again stops recording and opens the review list. Delete mistakes, edit notes, and drag a step or use the move buttons before export.
7. Consecutive typing in the same field is merged into one step.
8. Mouse movement without a click is not recorded.

Each step keeps the application, process, window title, role, name, automation id when the platform exposes one, tree path, bounds, value, and the action. When the browser exposes them, the step also keeps the HTML id, tag, and class. If the element is in a Chromium browser with the Uni-Recorder extension enabled, the step also keeps a frame chain, a short selector that can find the same node after reload, and a full absolute XPath for archival. Password and other secure fields are stored as redacted typing steps. The secret text is not written. If an application exposes no accessibility tree, the step falls back to the window plus coordinates and is marked less reliable.

Export writes two files:

- JSON with the structured session, including the frame chain, short selector, archival absolute XPath, shadow path, and HTML fallback fields
- a readable step list that starts with a prompt telling the AI to generate an automation script or a deterministic procedure, preferring element identity over coordinates. Browser steps include `frame_chain`, `selector`, `xpath`, and the HTML id, tag, and class when those were recorded. The short selector is the preferred locator.

Default export folder: `Documents/uni-recorder`. If the desktop has no Documents folder configured, the recorder creates `~/Documents/uni-recorder`.

## Accessibility backends

These are real platform implementations, not coordinate or screenshot detectors.

| Platform | Hit test | Notes |
| --- | --- | --- |
| Windows | UI Automation `CUIAutomation8` / `IUIAutomation2` `ElementFromPoint`, with MSAA `IAccessible` as a supplement through `AccessibleObjectFromWindow` and `AccessibleObjectFromPoint` | Low-level mouse and keyboard hooks |
| macOS | `AXUIElementCopyElementAtPosition` on the system-wide object and on the application under the point | Requires Accessibility permission. Input uses a `CGEvent` tap |
| Linux | AT-SPI over D-Bus, `org.a11y.atspi.Component.GetAccessibleAtPoint` in window coordinates, then screen coordinates | If a toolkit does not implement that method, the same AT-SPI tree is walked by component extents. The same AT-SPI path is used on X11 and Wayland. X11 uses XInput2. Wayland global input needs readable evdev devices or an X11/XWayland display |

Typing is bound to the focused accessibility element when that element is a real control, because the caret is often not under the pointer. If the platform only reports a window frame, the recorder uses the last reliable click target, then the element under the pointer. Clicks and scrolls are bound to the element under the pointer.

While a note is open, typed keys go into the note. They are not also delivered to the application under the pointer. On Linux this uses an X11 keyboard grab. On Windows the low-level keyboard hook swallows those keys. On macOS the event tap drops them.

## Chromium extension

Browser elements move when a page is reloaded, and micro-frontend pages often put the real control inside a cross-origin iframe. The accessibility hit test still runs first and is unchanged. When the element under the pointer belongs to Chrome, Edge, Chromium, Brave, Opera, or Vivaldi, and the Uni-Recorder extension is enabled in that browser, the recorder asks the extension for a DOM identity.

The extension returns:

- a frame chain from the top page to the frame that owns the element
- for every iframe hop, a selector that finds that iframe again in its parent document
- a short selector scoped to the innermost frame
- a full absolute XPath for the target, and for each iframe in the chain
- open shadow hosts, when the point landed inside an open shadow root

Same-origin iframes use the same chain. The parent document cannot read a cross-origin child, so each frame answers from its own content script. Nested cross-origin frames are followed one hop at a time.

The selector is shortened in this order, and uniqueness is checked in the document or shadow root that owns the node:

1. a stable unique `id`
2. a stable unique attribute: `data-testid`, `data-test`, `data-qa`, `data-cy`, `name`, `aria-label`, or `placeholder`
3. a relative CSS path from the nearest stable ancestor, with `:nth-of-type` only when that is required for uniqueness
4. a relative XPath starting with `//`

Generated ids are rejected: ids that start with a digit, UUIDs, React `useId` values, and ids with long digit runs. The short selector is the preferred locator. The absolute XPath is stored beside it for archival, including for each iframe hop. If that XPath cannot be built or is not unique, the field is left empty and the step records why. A node inside a shadow root has no document XPath; the step keeps the shadow host path and records that limitation.

If a frame does not answer, or an open shadow root cannot be entered, the step keeps the accessibility identity and marks the DOM selector `partial` or `unavailable`. The recorder does not invent a selector. A closed shadow root cannot be inspected; `elementFromPoint` stops at the host, so the stored selector names that host.

### HTML fallback without the extension

These fields come from the platform accessibility APIs and stay available when the extension is missing:

- Linux AT-SPI object attributes `id`, `tag`, and `class`
- Windows UI Automation `AutomationId`, which Chromium uses for the HTML id, plus IAccessible2 attributes `id`, `tag`, and `class`
- macOS `AXDOMIdentifier` for the HTML id, which is separate from `AXIdentifier`. Class comes from `AXDOMClassList`. Tag is read from `AXDOMTagName` when the browser exposes it

### Load the unpacked extension

1. Build `uni-recorder` and start it once, or run `uni-recorder hit-test`. The recorder writes native-messaging manifests for the current binary.
2. Open `chrome://extensions`, `edge://extensions`, or the equivalent page.
3. Turn on Developer mode.
4. Choose Load unpacked and select the `extension` directory in this repository.
5. Leave the recorder running. The extension reconnects on its own.

The extension id is fixed by the public key in `extension/manifest.json`: `cmpknbmpbafhkbhdkgahlmnhbbgcpdno`.

Branded Chrome may refuse `--load-extension`. Loading the unpacked extension from the extensions page is the supported path. For an automated check, Chrome for Testing, or Chrome with `--disable-features=DisableLoadExtensionCommandLineSwitch`, can load the same directory.

### How the recorder finds the extension

The recorder listens on `127.0.0.1`, starting at port `17321` and trying the next ports if that one is taken. It writes the chosen port to:

- Linux: `~/.config/uni-recorder/bridge.json`
- macOS: `~/Library/Application Support/uni-recorder/bridge.json`
- Windows: `%APPDATA%\uni-recorder\bridge.json`

Chrome does not let an extension open that socket directly. The extension connects with native messaging to the host `com.uni_recorder.bridge`. Chrome starts `uni-recorder` with the extension origin as an argument; that invocation runs the native host, which connects to the localhost port and forwards length-prefixed JSON.

On startup the recorder installs the native-messaging manifest here:

- Linux: `~/.config/google-chrome/NativeMessagingHosts/com.uni_recorder.bridge.json`, and the matching Chromium, Edge, Brave, Opera, and Vivaldi directories. A browser started with a custom `--user-data-dir` reads `NativeMessagingHosts` inside that profile directory instead, so the same manifest has to be copied there.
- macOS: `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.uni_recorder.bridge.json`, and the matching Chromium, Edge, Brave, Opera, and Vivaldi directories
- Windows: `%LOCALAPPDATA%\uni-recorder\com.uni_recorder.bridge.json`, plus the Chrome, Edge, Chromium, Brave, Opera, and Vivaldi native-messaging registry keys under `HKCU`

The manifest `path` is the `uni-recorder` binary that installed it. If you move the binary, start the recorder again so the manifest is rewritten. The allowed origin is only `chrome-extension://cmpknbmpbafhkbhdkgahlmnhbbgcpdno/`.

`uni-recorder hit-test X Y` prints the accessibility target and, for a Chromium window, the DOM identity. `uni-recorder resolve-dom FILE` reads a saved `dom` object and asks the extension to find that frame chain and selector again. The recorder window must be running, or `hit-test` / `resolve-dom` must be running, so the localhost bridge exists before the browser asks for a selector.

### Limits

- The extension has to be installed and enabled in the browser that owns the point. Otherwise the step keeps the accessibility identity and the HTML fallback fields, and the DOM selector is marked unavailable.
- Screen-to-page mapping converts the recorder's device-pixel point into CSS pixels and uses the browser window position plus the toolbar size. On Linux, Chrome's reported window height includes a bottom frame, and the locator accounts for that. A point on the browser chrome, a bookmark bar the formula does not see, or a transformed page, can still miss.
- Several iframes with the same URL are paired by frame order. Distinct iframe URLs, or a unique iframe selector, are more reliable.
- `chrome://`, the Chrome Web Store, and other pages that block content scripts cannot be resolved.
- The bridge accepts one native-messaging connection at a time. Start one recorder.
- Windows and macOS HTML fallbacks are implemented in the platform backends. They were not executed in the Linux session that verified the extension.

## Build and run on Windows

The author's machine is Windows. Install [Rust](https://rustup.rs) with the MSVC toolchain, plus Visual Studio Build Tools with the C++ workload.

```bat
rustup default stable
cd uni-recorder
cargo build --release
target\release\uni-recorder.exe
```

No extra UI Automation install is required on Windows 10 or 11. The recorder creates `CUIAutomation8`, uses `IUIAutomation2` timeouts, and always queries MSAA `IAccessible` as a supplement. If an older application only exposes MSAA, the step says so.

Useful checks:

```bat
target\release\uni-recorder.exe status
target\release\uni-recorder.exe hit-test 400 300
```

`hit-test` prints the accessibility element at a screen point.

## Build on Linux

```bash
sudo apt-get install -y libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libx11-dev libxi-dev libgl1-mesa-dev
# AT-SPI must be running in the desktop session (at-spi2-core).
export GTK_MODULES=gail:atk-bridge   # helps older GTK apps publish a tree
cargo build --release
./target/release/uni-recorder
```

The session bus must be reachable. If `DBUS_SESSION_BUS_ADDRESS` is the legacy value `autolaunch:`, Uni-Recorder resolves the real socket from `~/.dbus/session-bus`.

Wayland: element hit-testing still uses AT-SPI. A portable global keyboard/mouse hook does not exist on every compositor. If `DISPLAY` is unset, Uni-Recorder reads `/dev/input/event*` when the user can open those devices (often membership in the `input` group). Otherwise recording of raw input is unavailable and that limit is logged. XWayland sessions with `DISPLAY` set use the X11 path.

## Build on macOS

```bash
cargo build --release
./target/release/uni-recorder
```

Grant the binary Accessibility permission in System Settings → Privacy & Security → Accessibility. Input Monitoring may also be required for the event tap.

Optional speech helper:

```bash
swiftc -O macos/SpeechNote.swift -o speech-note
```

Place `speech-note` next to the `uni-recorder` binary, or set `UNI_RECORDER_SPEECH_HELPER`.

## Shortcuts and config

Created on first launch at:

- Windows: `%APPDATA%\uni-recorder\config.toml`
- macOS: `~/Library/Application Support/uni-recorder/config.toml`
- Linux: `~/.config/uni-recorder/config.toml`

```toml
record_shortcut = "alt+r"
annotate_shortcut = "alt+e"
note_shortcut = "f8"
speech_pause_secs = 1.4
```

Escape cancels an open annotation without storing a marker.

Hold `note_shortcut` (default `f8`, or a chord such as `ctrl+alt+n`) while clicking or typing to attach a note to that operation. Shortcuts can also be changed on the in-app settings page and apply immediately.

If a config still has the previous defaults `ctrl+shift+f9` and `ctrl+shift+f10`, Uni-Recorder rewrites those two values to `alt+r` and `alt+e`. A shortcut you changed yourself is kept.

The recorder window uses Simplified Chinese. Recorded page text, selectors, and XPaths stay in the form the page and browser exposed. During recording and annotation the window becomes a transparent overlay: the companion follows the pointer on the left, status and notes sit immediately to its right, the hovered element is outlined, and notes are typed into a compact chip rather than a form. The chip names the locked element and reports voice status: listening, recognized text, or voice unavailable while typed input still works. The companion bobs while idle, reacts while speech is being captured, and shows a saved mark after the note is stored. Enter saves the note. An empty Enter stores a marker. Escape cancels it. A spoken note is saved after a pause when the platform speech backend can transcribe it. On this Linux desktop, spoken notes need a local `whisper` or `vosk-transcriber` install; typed notes always work. Chinese text uses a system CJK font: WenQuanYi Micro Hei or Droid Sans Fallback on Linux, Microsoft YaHei or SimHei on Windows, and Hiragino Sans GB, Songti, or PingFang on macOS. Review steps can be reordered by dragging the handle, or with the move buttons.

## Voice

- Windows: SAPI shared dictation. A speech language pack must be installed. If SAPI cannot start, typed notes still work.
- macOS: Speech framework via the optional helper above. Offline availability depends on the system language model and permissions.
- Linux: there is no built-in offline recognizer. Typed notes always work. If `whisper`, `whisper-cli`, or `vosk-transcriber` is on `PATH`, and `pw-record` or `arecord` can capture audio, spoken notes are transcribed locally. Uni-Recorder does not invent transcripts.

## Permissions and known limits

- Password fields are redacted. A field is treated as secure when the platform marks it protected, when the role is a password role, or when the accessible name clearly says password.
- Some toolkits publish incomplete trees. Those steps keep whatever identity is available and may be marked medium or low reliability.
- Linux `AccessibleId` is often empty, including in Chromium. Role, name, and tree path are then the stable identity.
- IME composition is recorded as the characters the platform delivers to the hook. Complex preedit sequences may appear as committed text only.
- The recorder ignores its own windows so the review UI is not written into the log.
- Wayland global input is limited, as described above.
- This Linux X11 session hit-tested Mousepad: the text area resolved as role `text`, and the Edit menu resolved as role `menu` with name `Edit`, both through `GetAccessibleAtPoint`.
- The same session enabled `org.a11y.Status.IsEnabled`, loaded the unpacked extension in Google Chrome 157, hit-tested a cross-origin iframe button, and got AT-SPI HTML id `confirm` plus selector `#confirm` and iframe selector `#checkout`. `uni-recorder resolve-dom` found that saved selector again.
- Wayland was not the session type here, so the Wayland AT-SPI path shares the same AT-SPI code but was not executed on a Wayland compositor.
- Windows sources were compile-checked for `x86_64-pc-windows-gnu`. A Windows desktop was not available, so UI Automation, MSAA, IAccessible2, the low-level hooks, SAPI, and the Windows native-messaging host were not executed.
- macOS was not compiled or run here. The Accessibility, event-tap, Speech helper, and macOS native-messaging sources are in the tree for a Mac build.
- The Chromium extension path is required on Windows, macOS, and Linux. Accessibility hit-testing still runs first. The extension then resolves the same screen point to a selector and iframe chain when the browser has the unpacked extension enabled.

## Tests

```bash
cargo test
```

Covered without a GUI: typing merge, password redaction, JSON export, readable export, and shortcut parsing. On a Linux desktop with AT-SPI, the hit-test integration test talks to the live accessibility bus.

## Cross-compile check

From Linux, with the MinGW target installed:

```bash
rustup target add x86_64-pc-windows-gnu
cargo +stable check --target x86_64-pc-windows-gnu
```

That checks the Windows sources. The release binary for daily use should still be built on Windows with the MSVC toolchain.

## License

This project is licensed under the MIT License. See [LICENSE](LICENSE).
