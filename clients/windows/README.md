# Freefall for Windows

The Windows client: the shared Rust core (`../core`) plus real Windows
backends. One binary, `freefall-windows`, talks to the brain over the loopback
WebSocket like the macOS app does.

```
freefall-windows [--brain ws://127.0.0.1:8765/v1/session] [--text "..."]
                 [--mode dry-run|background|guide] [--private APP] [--seconds N]
freefall-windows --fake ...      # fake backends, any OS: nothing captured or touched
```

Dry-run is the default. Full screen is the default capture scope; `--private
APP` (the executable name, e.g. `notepad`) binds the session to the topmost
running instance of that app (pid plus process creation time). Background
mode needs `--private APP`: it only acts on the bound app, and a full-screen
session binds none. The client prints what it shares before the first
frame, and Windows draws its yellow capture border around it while the run
lasts. `--private WindowsTerminal` is refused: its tabs can hold other
programs, so the agent could see or type into the wrong one. Start a shell in
a console window of its own (`conhost.exe powershell`) and name the shell.
A Store app is found by its own executable (`Notepad`, `CalculatorApp`), not by
ApplicationFrameHost, which draws every Store app's frame:
`--private ApplicationFrameHost` is refused for that reason. When no window
matches, the error lists the visible windows it considered (title, executable
file name, and why each did not count); titles can name your files, so edit
them before sharing that list.
Esc twice stops everything.

Command results and replies go to stdout. The exit status is 0 when the task
is done, when you stopped it with Esc twice, or when there was no `--text`
(a connection check); 1 when the brain stopped the task, `--seconds` ran out
first or the run failed (no brain, for one), with the reason on stderr; 2 for bad arguments, including a blank
`--text`. The Linux client (`freefall-linux`) shares this runner.

If every build script fails on Windows with `LNK1104: cannot open file
...build_script_build-*.exe`, the checkout path is too long: files under
`clients\target` add about 130 characters, and the linker cannot open paths
over 260. Clone to a shorter path, or point Cargo at a short folder for the
session:

```powershell
$env:CARGO_TARGET_DIR = "C:\ft"
```

## The app (`freefall-app`)

`freefall-app` is the same client with a window, like the macOS app's
menu-bar popover:

- **Icon in the notification area.** Click it to show or hide the window;
  right-click for Quit. Closing or minimizing the window only hides it. Its
  title shows the version.
- **Ask field and history.** Type a request and press Enter; replies,
  results and errors are listed above it. Send becomes Stop while a task
  runs. When a Drive task starts the window hides, so no click meant for
  the app under it lands on it; the pill takes over.
- **Pill.** A dark bar at the bottom of the screen shows listening, the
  step a task is at, a question, and the result for a few seconds, whenever
  the window is hidden (listening and questions always show). It never takes
  the focus, and clicks pass through it while a task runs: Esc twice stops.
- **Mode.** Four buttons: Dry-run (the default: nothing acts until you pick
  another mode), Background, Guide and Drive. Drive is off, and leads to
  Settings, until "Allow Drive mode" is checked, saved and confirmed once.
- **Settings.** The Settings button opens a second page: model, key (and
  whether one is saved), Private mode, Drive and spoken replies. Nothing
  changes until Save.
- **ChatGPT plan.** Continue with ChatGPT in Settings signs in through the
  browser and switches tasks to `chatgpt-plan:<model>`, with no API key; the
  same button then shows the account, Manage usage and Sign out. The app only
  runs `freefall chatgpt login|status|logout`: tokens stay with the brain.
  Push to talk is not part of the plan and still needs an OpenAI key.
- **Open.** In Drive only, the model can write `open "Microsoft Edge"` or
  `open "https://..."` (session.create capability `open`). An app opens
  from the Start menu: a Store app by its id, or a shortcut only when it
  points at an `.exe` on a local fixed disk (that `.exe` starts alone, or,
  when the shortcut adds options, the shortcut opens as a Start menu click
  would; shells, script hosts and installers never open this way). Store
  apps also match by package name, which is not translated; one name listed
  twice opens the first.
  An exact name wins, else the one name that contains it; several match:
  refused with the names. A link must be http(s) to a named host (no IP,
  no localhost, no user info) and opens in the default browser only after
  Now in the pill. Background, Guide and Private mode never
  open; Dry-run plans it.
- **Confirmations.** When the brain asks before a send, delete, payment or
  password, the pill asks and counts down (15 s). Now
  does it; Cancel, Stop or the end of the countdown does not. For Return where
  the focused element is the reason (a cell of a sheet, in Excel, Calculator,
  Word or Notepad), Allow for this task
  also answers yes to that same question until the task ends or Stop, in Drive
  and only while the same window (and title) is in front; links, named
  buttons (Send, Delete) and typed text are asked every time. The question is
  never cut short: one that cannot fit on the screen is a no.
  Esc twice or a takeover while it waits turns a Now into a no.
- **Companion.** Freefall's own pointer, a blue arrow with the command's
  text, glides to where each pointer command acts; hidden when the task ends.
  It is drawn: in Background your pointer stays yours, in Drive the real one
  moves too.
- **Push to talk.** Hold Ctrl+Space (Ctrl+Shift+Space when another program
  has Ctrl+Space) to talk; the default microphone is recorded as PCM16 at
  24 kHz while the keys are held and 0.3 s more (the end of the last word),
  then the brain transcribes it. The pill says Listening once Windows has
  opened the microphone. The Talk
  button does the same: press to start, press again (or Send on the pill) to
  end; Esc twice also ends it. With an
  OpenAI key saved, the app names OpenAI speech
  (`--stt openai:gpt-transcribe`) to the brain it starts and says so
  in the window; without one, push to talk is off. Like a typed ask, the
  first press asks first and records nothing: the disclosure names every
  company that gets something ("OpenRouter, and OpenAI for your voice"),
  and is asked again when that changes. As on macOS, the app's speech
  choice replaces an `stt` set in the config file.
- **Live voice.** Live on the home page keeps the microphone open and
  talks to `openai-realtime:gpt-realtime-2.1` until End Live. It needs a saved
  OpenAI key, whatever the task model is, and asks every time: the microphone
  and the screen go to OpenAI all the time, billed to that key. The pill stays
  on the screen with "mic on" (or "mic off"), "screen shared" and the cost so far (`live.usage`; tasks handed
  to the planner are not in it). It answers in writing. It ends with End Live,
  Stop, Esc twice, a change of mode or settings, after 2 minutes of silence,
  once the cost it was told reaches $1, or at the daily limit in Settings
  (30 minutes by default). Mute closes the microphone ("mic closing" until the
  brain answers `live.muted`: no sound waits any more); the screen is still
  sent. It answers in the language chosen in Settings. Ending Live also
  ends what it had handed to the planner. Push to talk is off
  meanwhile.
- **Model and key.** The model (`vendor:model`, `fake:demo` by default) is
  saved in `%APPDATA%\Freefall\app.txt`; the key goes to Windows Credential
  Manager as `Freefall:<ENV NAME>` and is handed only to the brain this app
  starts, as its environment (never written to a file or sent anywhere).
- **The log.** `%LOCALAPPDATA%\Freefall\logs\freefall.log` (at most 1 MB, plus
  the one before) says what happened and when: the kinds of steps, how
  long they took, how they ended and the error codes. Of a request, a reply, a
  typed text or an unknown line it keeps only the length (`journal.rs`), so it
  can be shared, and nothing sends it. Settings > Copy the log puts its last
  lines on the clipboard, also without what an older version wrote.
  Each line also has the seconds since the app started, which a change of the
  computer's clock does not move, and each paid call to a model says what it
  cost at the list price (an estimate, not a bill).
  `python clients/scripts/measure_log.py freefall.log` sums both up; the cap
  of Live covers only its voice and transcription.
- **The brain.** The app finds or starts the brain the way `freefall-windows`
  does (`brain.rs`, below): the installed brain next to `bin\`, with a fresh
  owner token it must prove before any frame is sent and
  `--only-named-hosted`, plus the saved model and only that model's key. It
  stops when the app quits. A brain you started yourself is used as is, and
  the window says it is not verified. Outside an install nothing is started:
  run `freefall-brain.cmd` (or `freefall serve`) first.
- **Disclosure.** Before the first frame goes to a provider, the app says
  what is sent and to whom, and asks once per provider.

- **Which app.** "Private mode" names one app (as `--private`): only its
  windows are captured and read. Without one, Background works in the app
  that was in front when you asked (clicked the icon or held the talk keys),
  sharing and reading only that app; Dry-run and Guide share the full screen.
  Only Drive opens apps by name (see Open); in the other modes open the
  app first.
- **Spoken replies.** Off by default; when on, replies are spoken with the
  Windows voice on this computer (no network). The talk keys or Stop
  silence it.
- **Guide ink.** `circle`, `arrow`, `highlight` and `clear` are drawn on a
  click-through layer over all monitors, until `clear`, the next ask or Stop.
- **Install.** The MSI puts `freefall-app.exe` next to `freefall-windows.exe`
  in `bin\` and adds it to the Start menu as "Freefall App", next to
  "Freefall" (the launcher).

`freefall-app --shots DIR` writes a picture of the window and of the pill in
each state, with no brain, microphone or saved settings.

Freefall's own windows (the window, the pill, the companion and the
ink) are excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`), so the
model never sees them. Frames are sent only while a task runs.

## What each part does

| Part | Windows API | Decisions (tested on any OS) |
|---|---|---|
| Process identity, window list | `OpenProcess` + `GetProcessTimes` (exited processes refused), `EnumWindows`, `IsWindowVisible`, `IsIconic`, `DWMWA_CLOAKED`, `DWMWA_EXTENDED_FRAME_BOUNDS` | `winlist.rs` |
| Capture, full screen | Windows.Graphics.Capture monitor item, D3D11 staging readback, WIC JPEG | `frame.rs` (crop, fit the longer edge to 1920) |
| Capture, Private mode | one capture item per top-level window of the target, composited on black; no window or a failed window capture means no frame; `Frame.owner` is the target | `frame.rs` (composite), `winlist.rs` (paint order) |
| Accessibility | `IUIAutomation`, `ElementFromHandleBuildCache` on the target's windows, one cache request (control view, subtree) | `uia.rs` (`to_ax`, rect mapping, re-locating an element) |
| Secure fields | `IsPassword` cached; the value is never in the cache request and is read afterwards for plain fields only, never for a password field or under one; a password field is never acted on by element | `uia.rs` (`reads_value`, `plan_act`) |
| Act, background | `InvokePattern`, `TogglePattern`, `SelectionItemPattern`, `ExpandCollapsePattern`, `ValuePattern.SetValue`, `SetFocus`; raw lines as messages posted to the target's own windows (`WindowFromPoint` checked against the target; keys go to the target thread's focus window, or, when Windows reports none because the app is in the background, its caret window, active window, then topmost window). The pointer never moves. Shortcuts with modifiers need drive mode. A posted message reports nothing back, so Background types only into edit controls whose text length it can read (and fails if it does not change), and refuses clicks and keys for WinUI, UWP, Chromium and Electron windows; `ValuePattern.SetValue` is read back too. | `uia.rs` (`plan_act`), `background.rs`, `winlist.rs` (`first_window`) |
| Act, drive | `SendInput`, every record tagged `EVENT_TAG` in `dwExtraInfo`; typed text goes one character per call with a 15 ms pause at every length (one burst lost and repeated characters in Windows 11 Notepad, and squeezing long lines down to 6 ms still corrupted 2,000-character runs, public #939); the brain refuses a Drive `type` line over 1,000 characters (about 15 s) and tells the model to split it; before each character after the first, a user key or button press, a scroll, lost hooks, a held modifier or another window in front stops the line and lets go of held keys; refused while the user holds left or right Shift, Ctrl, Alt or Win (keys the agent holds itself are left out); in Private mode every point and press must be on the target's window and keys go out only while it is in front; punctuation through `VkKeyScanExW` on the foreground layout | `keys.rs` (`drive`, `pace_typing`, `modifier_guard`, `require_on_target`) |
| Held keys and buttons | what the agent holds (`hold control`, `hold mouse`) is tracked and let go of on Esc twice, takeover, `release all`, a `SendInput` that Windows cuts short (including a character left half typed) and exit; `computer.input.nack` lists what was released | core `plan::Held`, `Input::release_all`; `keys.rs` |
| Esc twice, takeover | `WH_KEYBOARD_LL` and `WH_MOUSE_LL` on their own thread, never swallowing input; the session polls them between brain messages and before every command; if the hook loop fails (`GetMessageW` returns -1) the session stops as if Esc was pressed twice | `hooks.rs`, core `safety.rs`, `session.rs` (`poll_user`) |

Esc twice stops the session in every mode. Takeover (user input interrupting
the agent) applies while commands run or the agent holds a key or button,
and not in background or guide mode, as in the macOS app: the rest of the
batch never runs and held keys are let go. A key, a click or the wheel takes
over at once; the mouse has to travel 48 pixels within half a second (the
macOS app's Assistive tolerance), so a nudge does not stop a task.

Esc twice may not reach Freefall while a window running as administrator
has focus: Windows does not pass input meant for an elevated window to a
non-elevated process's hooks. Click a normal window first, or close the
terminal running `freefall-windows`. The client says so before the first frame.

Drive mode needs a consent UI the headless binary does not have, so
`freefall-windows` refuses `--mode drive` today (TODO in
`clients/core/src/runner.rs`). The drive fixes above are tested with fakes on
any OS and, on the Windows runner, by `tests/e2e_windows.rs`; none has run on
a real desktop yet.

The session sends `platform: "windows"` in `session.create`, so the brain plans
ctrl shortcuts (`cmd` is the Windows key there), the safety gate confirms
Shift+Delete and checks other combos for risk, and typed text goes through
the Windows shell deny rules.

Coordinates: the client is per-monitor DPI aware (v2), so global points are
physical pixels and every display reports scale 1. Full-screen capture uses
the primary monitor (display 1). At startup, `--private APP` picks the monitor
showing the largest part of the app's topmost visible window. It stays on
that monitor for the session. If you move the app to another monitor, start
a new session there.

## Tests

```
make test-windows      # every decision above, on any OS
make check-windows     # the real backends type-check for x86_64-pc-windows-msvc, warnings denied
make test-clients      # plus the real brain: tests/brain_platform.rs checks ctrl is planned for this client
```

`tests/e2e_windows.rs` runs on a real Windows desktop only (the
`windows-latest` CI job sets `FREEFALL_WINDOWS_E2E=1`): it starts the brain
with a scripted fake model and the fixture app (`src/bin/fixture.rs`: a Name
field, a Password field holding a known secret, a button), binds to the
fixture in Private mode, types into the field and presses the button through
UI Automation, and checks that the fixture saw the press, the secret never
appeared in any tree, every read and frame was the fixture's, a full-screen
frame is a JPEG of the primary display, and the hooks turn the user's Esc
twice into a stop while ignoring the agent's own tagged Esc.

## Windows CI coverage

The [CI workflow](../../.github/workflows/ci.yml) runs Clippy and the Rust
client tests on a Windows runner, then the desktop end-to-end tests against
the fixture app: capture, UI Automation and the hooks. The separate `msi` job
builds the installer, then installs, checks and removes it.

Try the release on your own setup and report differences, especially for
particular apps, Windows versions and display configurations.

## Packaging

`packaging/build-msi.ps1` builds `Freefall-<version>-x64.msi` (WiX 5, pinned):
the release client in `bin\` (added to PATH), the python.org Windows
embeddable Python in `brain\python\` (version and SHA-256 pinned in the
script), the brain and its dependencies next to it, `freefall-brain.cmd`
to start it on loopback, and `freefall.cmd`, the Start menu entry. Only
`bin\` goes on PATH, so `bin\freefall-brain.cmd` runs the brain launcher one
folder up: `freefall-brain.cmd` (arguments pass through, e.g. `--port 8799`)
and `freefall-windows` both work by name in a new terminal (public #1105).

- **Started by hand.** `freefall-windows` run from a terminal, without
  `--fake`, starts the bundled brain itself when nothing listens at `--brain`
  (public #1213: it used to stop at "connection refused"). It finds the brain
  one folder above its own `bin\` (`brain\python\python.exe`), runs it the
  way `freefall-brain.cmd` does on the `--brain` port, waits up to a minute
  for it to listen, prints its notes (a missing model key, for one), and
  stops it when the run ends; the brain also exits when the client's pipe to
  it closes. If the brain exits before it listens, never listens, or dies
  during the run, the error ends with the brain's own output, one `brain:`
  line each. `--fake` never starts one (it is the Start menu entry's check),
  and a client outside an install adds how to start a brain to "cannot reach
  the brain".

- **The brain proves it is ours.** A brain the client or the Start menu entry
  starts gets a fresh 32-byte owner token in `FREEFALL_OWNER_TOKEN` (the
  entry makes it with the bundled Python). Every client run sends a fresh
  nonce and HMAC-SHA256(token, "freefall owner app\n" + nonce) in
  `session.create` and needs HMAC-SHA256(token, "freefall owner brain\n" +
  nonce) back in `session.created`: the Mac app's handshake. Until then the
  client acts on nothing the brain sends (no command, element table or
  confirmation reply), and without it the run stops with "brain not
  verified" before any frame. The token never crosses the socket. If another
  program (not a Freefall brain) holds the asked port, the client starts its
  brain on the next free one, up to 10 ports on. A brain started by hand
  (`freefall-brain.cmd`, no token) is used as it is, and the run prints
  "brain not verified: this launch did not start the brain".

- **A second launch.** A brain started with a token serves only the
  Freefall that started it. A second Start menu launch, or
  `freefall-windows` in a terminal, while that brain runs is refused by
  it: the client says "another Freefall is running ... Close that Freefall
  first (on Windows, the "Freefall brain" window on the taskbar)" and exits
  3, and the Start menu entry prints "Freefall is already running" at once
  instead of waiting a minute for a second brain that cannot get the port.
  If the first launch's brain window was closed, `freefall-windows` starts
  its own brain with a fresh token.

- **Keys and hosted services.** The brain the client or the Start menu entry
  starts keeps the keys set in the shell (that is where the planner's key
  lives on Windows), but runs with `serve --only-named-hosted`: the safety
  check and speech-to-text use a hosted model only when you named one
  (`decider` / `stt` in the brain's config file, `FREEFALL_DECIDER` /
  `FREEFALL_STT`, or `--decider` / `--stt` to `freefall-brain.cmd`).
  Otherwise the safety check is the offline `local` checker and push to talk
  is off, even with `OPENAI_API_KEY` set, and the brain prints a `note:`
  saying so (public #1250). Every run then prints which hosted services the
  brain sends the screen, text or audio to, from its `session.created`, for
  example `hosted services the brain sends screen, text or audio to:
  Anthropic (planner)`. A self-hosted server is named when its
  `FREEFALL_<VENDOR>_BASE_URL` in this shell is not loopback; an
  OpenAI-compatible server without one is named as "set in the brain's
  config". `freefall-brain.cmd` run by hand does not add the flag.

- **What a user sees.** The installer shows the license, its progress and a
  last page that says where Freefall was installed and that it is in the
  Start menu (WiX's UI extension, pinned to the WiX version). The Start menu
  entry "Freefall" (all users) runs `freefall.cmd`. It first says that the
  Windows preview plans each task and shows what it would do, and does not
  click or type yet. It starts the brain in its own minimized window through
  `freefall-brain.cmd`, unless a brain already answers. It waits up to a
  minute for the connection check to pass (`freefall-windows --fake` with no
  task: fake backends, so the check installs no input hooks and captures no
  screen), then asks for tasks and runs each one with `freefall-windows` in
  dry-run. `cmd.exe` runs both launchers, so no new program ships for them;
  the build writes them with CRLF line ends. Apps and features lists Freefall
  with links to the project and its issues, and removes it.
- **Package check.** Before installing anything, the `msi` CI job and the
  release job run `scripts/ci/check_msi.py tables` on the built MSI. It reads
  the MSI's own database and fails unless it ships `freefall.cmd`, both
  `freefall-brain.cmd` copies, the client, the brain's `python.exe` and
  `LICENSE.txt`, the Start menu entry running `freefall.cmd`, the PATH entry,
  the setup pages and the upgrade code. The v0.2.0 MSI had no launchers, no
  Start menu entry and no setup pages (public #1440, #1462). The same script
  runs locally with msitools: `python3 scripts/ci/check_msi.py tables <msi>`.
- **No Visual C++ runtime needed.** The client links the C runtime in
  (`+crt-static`): a clean Windows has no Visual C++ runtime, and the
  v0.2.0 client needed `VCRUNTIME140.dll`. The CI runners have that runtime,
  so the build checks the client's imports (`check_msi.py imports`) instead.
- **Install check.** The `msi` CI job and the release job run
  `packaging/check-msi.ps1` on the runner after the build. It installs the
  MSI silently and checks the Apps and features entry (name, version,
  publisher, uninstall command), the Start menu entry and its target, the
  installed files, that the installed brain imports, and, with the PATH a
  new terminal gets, that `freefall-brain.cmd` and `freefall-windows` are
  found by name and the brain starts by name. Then it uninstalls
  and checks that the entry, the Start menu entry and the folder are gone.

- **Signed Python.** Windows Smart App Control, which runs only signed or
  reputable code, blocked the unsigned `_asyncio.pyd` and `_overlapped.pyd` of
  the earlier standalone CPython, so the brain could not start (public #810).
  python.org's embeddable Python is signed, and the build fails unless every
  `.exe`, `.dll` and `.pyd` in it has a valid signature from an exact,
  expected signer, matched by certificate thumbprint and common name: the
  Python Software Foundation for everything except `vcruntime140.dll` and
  `vcruntime140_1.dll`, which are Microsoft's: their own signature ("Microsoft
  Windows Software Compatibility Publisher"), or the Windows system catalog's
  ("Microsoft Windows"), which Windows can report instead because it ships the
  same DLLs. The SHA-256 pin on the archive fixes the files themselves. A
  failed check lists every file that did not match. `msvcp140.dll` and
  `msvcp140_1.dll`, which ONNX Runtime (speech on this PC) needs, come from the
  build machine's Visual Studio and must have a valid Microsoft signature.
- **Hash-locked dependencies,** as the macOS DMG does: every dependency is an
  exact pin in `pyproject.toml` (with `pywin32`, mcp's Windows-only
  dependency, under a `sys_platform == 'win32'` marker), installed from
  `scripts/brain-lock-windows.txt` (`python3 scripts/dmg_brain.py lock`
  regenerates it with `uv pip compile --python-platform x86_64-pc-windows-msvc
  --generate-hashes`) with `--require-hashes --no-deps`, wheels only, from
  PyPI only, with `PIP_CONFIG_FILE` set to the null device and no `PIP_*`
  variable from the build machine. The build fails if the lock and the pins
  differ or if pip installed anything that is not an exact pin. The embeddable
  Python has no pip, so a host Python of the same minor version installs into
  its `Lib\site-packages` through a throwaway build venv, and the brain itself
  is built offline (`--no-build-isolation --no-index`) with the locked
  setuptools.
- **Only what the brain runs,** as the macOS DMG does (`PRUNE_SITE` in
  `scripts/dmg_brain.py`). setuptools is left out after the build: its
  unsigned launchers would ship, and its `distutils-precedence.pth` would run
  at every brain start. Of pywin32 only what mcp imports stays: `pywintypes`,
  `win32api`, `win32con` and `win32job` (with `_win32sysloader` and the
  pywintypes DLL). Pythonwin, COM, ISAPI, the service host, the demos, tests,
  headers and the other extension modules are left out. The build, and the
  install check on the installed copy, import these modules and fail if they
  do not load.
- **Still unsigned:** the client and the compiled parts of some dependency
  wheels (cffi, cryptography, msgpack, pillow, pydantic-core, pywin32,
  rpds-py, websockets). The build prints them; Smart App Control judges those
  by reputation.
- **Isolated brain:** `freefall-brain.cmd` runs `python.exe -I -B`, so user
  site-packages, `PYTHONPATH` and `PYTHONUSERBASE` cannot load code into it.
- **No build-machine paths:** the client is built with `--remap-path-prefix`
  for the checkout and the cargo home, pip installs with `--no-compile`,
  `direct_url.json` and the console-script launchers are removed, byte-code is
  compiled once with
  `python -B -m compileall -f -s <stage> -p brain\python --invalidation-mode unchecked-hash`,
  and the build fails if any staged file still names the checkout, the stage
  folder or the cargo home.

It builds a file; it does not sign, upload or publish. The `msi` CI job runs it
on every pull request, with Python 3.13 as the host.

```
pwsh clients/windows/packaging/build-msi.ps1 -HostPython python
```
