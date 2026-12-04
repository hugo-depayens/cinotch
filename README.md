<div align="center">

# CiNotch

**A notch under your laptop camera, for Windows.** It shows GitHub Actions, Claude Code sessions and limits, what's playing, hardware temperatures and whether your sites are up. Like a "live island", it pops out for volume, brightness, headphones, charging, downloads, the camera turning on, meetings and app notifications. Inside you get a Claude chat, a file shelf, tasks, a clipboard history, localhost ports, an eyedropper and your own command tiles.

Native Rust: Win32, Direct2D, DirectWrite, WinHTTP, WASAPI. No browser, no Electron. One ≈1.5 MB file using about 20 MB of memory. No keys in the code: whatever it needs comes from your own computer.

**Not a developer?** Pick "For everyone" in the first-run wizard. GitHub is switched off completely, and you get music, system stats, the pocket and the live island.

<img src="docs/img/hero.png" alt="CiNotch expanded under the camera" width="100%">

</div>

---

## Install in a minute

1. Download **`ci-notch.exe`** from [Releases](../../releases/latest).
2. Run it and click **Yes** when asked "Install CiNotch?".

The app copies itself to `%LOCALAPPDATA%\Programs\CiNotch`, adds shortcuts to the desktop and Start, and starts with Windows. No admin rights needed. Click "No" to just run it without installing.

> Windows SmartScreen may warn that the file isn't signed. Click "More info" → "Run anyway". If you'd rather not trust a prebuilt exe, build it yourself with one command (see [Building](#building)).

On first launch a three-step wizard asks:

| 1. Where should the notch live? | 2. What should it show? |
|:--:|:--:|
| <img src="docs/img/setup-2.png" width="420"> | <img src="docs/img/setup-3.png" width="420"> |
| Under the camera, top left, top right, or docked to the **left or right edge** of the screen. | **For coding** (GitHub CI/CD, Claude Code, site checks, ports) or **For everyone** (no GitHub at all). Every tab can be switched on or off. |

The language (English or Russian) is chosen on the first step, and it follows your Windows language by default. You can change all of this later in Settings or with "Run setup again".

**GitHub sets itself up** if Git is already signed in to GitHub on this computer (Git for Windows, GitHub Desktop, `gh`). Open the gear and pick an organization.

Uninstall: `ci-notch.exe --uninstall`. This removes the app, shortcuts, autostart, settings and the Claude Code hooks.

### Updates

CiNotch checks GitHub Releases every 6 hours. When a new version is out, the island tells you; click it (or Settings → App → Check for updates). The new exe is downloaded, verified against the `ci-notch.exe.sha256` file published with the release, swapped in, and the app restarts. Turn this off with "Check for updates" in Settings → App.

---

## What it does

### Collapsed: one line

<img src="docs/img/collapsed.png" alt="Collapsed notch" width="560">

A colored dot and the latest run ("CI · running 3:34"), with the time and author of the latest commit on the right. While a build runs, a thin progress bar slides along the bottom. The glow underneath shows the overall status: green for success, yellow for running, red for failed.

With GitHub off, the collapsed notch is calm: the clock and date, or what's playing. When a calendar meeting starts within the hour, it replaces the date.

<img src="docs/img/calm.png" alt="Calm collapsed notch without GitHub" width="560">

### Hover: a panel with tabs

Tabs run down the left: CI/CD, Claude Code sessions, Ask Claude, Pulse, Pocket, System, Music, Tools, Terminal. Only the tabs you enabled are shown; with GitHub off, hovering opens the first tab you do use, never an empty CI page. CI pages scroll with the wheel, a touchpad swipe (one gesture, one page) or the dots at the bottom. Click a row to open that run or commit on GitHub.

| CI/CD | Build |
|:--:|:--:|
| <img src="docs/img/ci.png" width="420"> | <img src="docs/img/build.png" width="420"> |
| Latest runs across all repositories: status, duration, how long ago. | A running build: current job and step, and roughly how long is left, based on the median of past successful runs. |

| Activity | Profile |
|:--:|:--:|
| <img src="docs/img/activity.png" width="420"> | <img src="docs/img/profile.png" width="420"> |
| The organization's commits this year, the current and the longest streak. | You on GitHub: followers, contributions this year and the contribution calendar, just like on github.com. |

| My repositories | |
|:--:|:--:|
| <img src="docs/img/repos.png" width="420"> | |
| Your recent repositories, private ones included: CI status, language, stars. | |

You can pick your own account instead of an organization in Settings; the CI pages then show your personal repositories.

When a new commit lands or a run starts or finishes, the notch expands by itself for a few seconds. The animation is synced to your display's refresh rate, so it doesn't stutter.

### The ears

| Left: now playing | Right: system and Claude |
|:--:|:--:|
| <img src="docs/img/media.png" width="420"> | <img src="docs/img/system.png" width="420"> |
| Spotify, YouTube in a browser, any Windows player: blurred cover art across the panel, play/pause, previous/next, seeking with the mouse, **repeat** (off / all / one) and **shuffle**, and a **volume slider for the player itself** (drag it or use the mouse wheel; other apps keep their volume). | The Claude Code limit ring. Click it for the System tab. |

The right ear can show CPU temperature, CPU load, the clock, or nothing. The GPU is only polled while that panel is open, so a sleeping discrete GPU stays asleep.

### System: pick your own tiles

| Overview | Choose tiles |
|:--:|:--:|
| <img src="docs/img/system-all.png" width="420"> | <img src="docs/img/system-tiles.png" width="420"> |
| CPU and GPU temperature and load, memory, VRAM, network speed, battery, free space on each disk, a bar per CPU core. Scroll for more. | Click **Tiles** and turn on what you need: Claude limits, CPU, GPU, RAM, VRAM, network, battery, disks, cores, top processes, VPN, antivirus, uptime. Detailed data is only gathered while the tab is open. |

- **VPN**: shows whether a VPN or a proxy is on, and which (WireGuard, OpenVPN, Tailscale, Cloudflare WARP, Amnezia…). An island pops up when it connects or drops; turn that off in the Tiles setup.
- **Antivirus**: what Microsoft Defender found in the last week and whether it was neutralized or needs a decision; a new detection pops up an island with a button that opens Windows Security. Works without admin rights; names of threats are shown only in the panel.

### Docked to a screen edge

| Collapsed at the edge | Expanded from the edge |
|:--:|:--:|
| <img src="docs/img/edge.png" width="120"> | <img src="docs/img/edge-open.png" width="420"> |
| A slim pill: status dot, time, music bars or timer, camera and mic dots. | The panel slides out from the edge. Drag the notch up or down to change its height. |

Drag the notch to the left or right edge of the screen (or pick "left edge" / "right edge" in Settings → Look) and it docks there instead of hanging under the camera.

### Claude Code sessions

<img src="docs/img/sessions.png" alt="Claude Code sessions" width="560">

Every running Claude Code: which project, what it's doing, who's waiting for permission, plus each session's cost and how full its context is. When Claude finishes or asks "may I?", the notch pops up as an island; click it to jump to that session's terminal window.

<img src="docs/img/island-claude.png" alt="Island: Claude needs permission" width="560">

This uses [Claude Code hooks](https://docs.claude.com/en/docs/claude-code/hooks). Turn on "Claude sessions" in Settings → Claude (or run `ci-notch.exe --claude-hooks`). Five lines calling `ci-notch.exe --hook` are added to `~/.claude/settings.json`; your own hooks and status line stay, and a backup `settings.json.cinotch-bak` is saved next to it. Turning it off removes only CiNotch's lines.

#### Allow or deny from the notch (opt-in)

<img src="docs/img/perm.png" alt="Permission request in the notch" width="560">

Turn on "Allow from the notch" in Settings → Claude. When Claude Code asks for permission, the notch shows **Allow** and **Deny**. If you don't answer within the wait time (30 s by default, adjustable), nothing is decided for you: the terminal asks as usual. This adds a `PermissionRequest` hook calling `ci-notch.exe --perm`; switching the option off removes it. It is off by default.

### Live island

<img src="docs/img/island.png" alt="Volume island" width="560">

The notch briefly stretches out to show volume and mute, brightness, connected headphones and their battery, charging and low battery, a file download, a new screenshot, a meeting starting in 5 minutes, and (optionally) notifications from other apps. Downloads and screenshots land on the shelf, ready to drag into any window. While an app is using the camera or microphone, green and orange dots light up in the collapsed notch. Right-click for a 5–60 minute timer that ticks right in the notch.

**App notifications** are off by default. Turn them on in Settings → Look; Windows asks once for access to notifications. CiNotch only reads them to show the title on the island and stores nothing.

### Pulse: up to five addresses

<img src="docs/img/pulse.png" alt="Pulse" width="560">

Add a site, an API or a server, and the notch checks it once a minute with a plain GET. A 200–399 reply means up; on failure it retries after 5 seconds so a one-off error doesn't cause noise. The bars are response times for the last half hour. When something goes down or comes back, an island pops up.

If the address returns a status-page JSON, the row shows a dot per service and the average uptime; click it for details: every service, uptime for 24 hours, 7 and 30 days, and a per-day strip. The button at the top opens the site itself (the address's domain without the path: `…/api/sla.json` → `https://status.example.com/`). Supported formats: `{overall, groups:[{services:[{name, state, uptime, days}]}]}`, plain `{services:[…]}`, and Atlassian Statuspage (`/api/v2/summary.json`).

<img src="docs/img/status.png" alt="Status page details" width="560">

### Pocket: shelf, tasks, apps, clipboard

| Shelf | Tasks |
|:--:|:--:|
| <img src="docs/img/shelf.png" width="420"> | <img src="docs/img/tasks.png" width="420"> |
| Drop a file, link or text onto the notch and it stays here until you drag it back out. | A short to-do list: **`Ctrl+Shift+T`** opens it ready to type, Enter adds, click marks done. |

| Apps | Clipboard |
|:--:|:--:|
| <img src="docs/img/apps.png" width="420"> | <img src="docs/img/clips.png" width="420"> |
| What was open last time. After a reboot, "Open selected" reopens it in one click; anything you untick isn't offered again. | Text, images and files you copied, wherever you copied them. Click a row to put it back on the clipboard. |

#### Clipboard: everything, from everywhere

<img src="docs/img/clip-pick.png" alt="Clipboard picker" width="560">

- **Works with RDP and virtual machines.** Copy something inside a Remote Desktop session, Hyper-V, VirtualBox, VMware or Parallels and it lands in the history with a source tag. Those apps hand over data late, so CiNotch retries for a couple of seconds and also double-checks the clipboard once a second in case Windows didn't announce the change.
- **Text, images and files.** Screenshots get a thumbnail (the last five images are kept), copied files are kept as a file list and paste back as files.
- **`Ctrl+B`** opens the history right where you are: ↑/↓ to pick, **Enter** or **1–9** pastes into the window you were working in, Delete removes a row, Esc closes. A global `Ctrl+B` takes the shortcut from other apps (bold in editors, bookmarks in browsers); change it or turn it off in Settings → Keys. Pasting into apps running as administrator may not work, since Windows blocks input from regular apps there.
- **Shared clipboard between your own PCs** (off by default). Turn it on, set the same code on every computer and list the others by name or IP. Text you copy on one appears on the others. It works only inside your local network, goes straight from PC to PC on port 47821 (Windows asks once to allow it), and is encrypted with AES-GCM using a key derived from your code. Copies older than two minutes are rejected.
- Kept in memory only; passwords from password managers are skipped.

Everything is stored locally in `%APPDATA%\CiNotch\`. The clipboard history can be turned off in Settings → App.

### Tools

| Ports | Eyedropper |
|:--:|:--:|
| <img src="docs/img/dev.png" width="420"> | <img src="docs/img/colors.png" width="420"> |
| What's listening on localhost: port, process, whether it's visible on the network. **Open** launches it in the browser, **Stop** quits the process (with a confirmation). The list scrolls. | Point at anything on screen and press **`Ctrl+Alt+P`**: the color's hex is copied and kept here. Click a swatch to copy it again. |

| Connections | Network |
|:--:|:--:|
| <img src="docs/img/conns.png" width="420"> | <img src="docs/img/net.png" width="420"> |
| A bit of Wireshark without the noise: which program talks to which address, grouped, with the protocol and whether it's the internet or your local network. Filter by name, port or address (`node`, `3000`, `!chrome` to exclude). Routine system traffic is hidden until you click **Routine hidden**. | Your local IP address, every adapter with its gateway and DNS, link speed, VPN status. **Get public IP** asks a public service only when you click it. Click any address to copy it. |

Each section (Ports, Connections, Network, Eyedropper, Tiles) can be turned off in Settings → Tabs.

Also here:

- **Microphone**: mute or unmute the default mic, or press **`Ctrl+Alt+M`** anywhere.
- **Keep awake**: stop Windows from sleeping or turning off the screen.
- **Tiles**: your own commands, like xbar. Each tile runs a command every N seconds and shows its output; click a tile to run it now.

```json
"widgets": [
  { "name": "IP", "cmd": "curl -s ifconfig.me", "every": 300 },
  { "name": "Branch", "cmd": "git -C C:/code/app branch --show-current", "every": 60 }
]
```

### Terminal: `Ctrl+Alt+T`

<img src="docs/img/term.png" alt="Terminal" width="560">

A small PowerShell right in the notch. Type a command, press Enter; output streams in. The current folder is kept between commands. As you type, it suggests: a gray completion (Tab accepts it) from your history, folders and files, and installed programs, plus chips with common next commands (`git status` after `git pull`, and so on). ↑/↓ walk through past commands, PgUp/PgDn scroll the output, Ctrl+C stops a running command, Ctrl+L clears. Uses PowerShell 7 if it's installed, otherwise Windows PowerShell.

### Ask Claude: `Ctrl+Shift+C`

<img src="docs/img/ask.png" alt="Asking Claude" width="560">

A chat with your local **Claude Code** (`claude -p`). Replies stream in with bold, `code`, lists and code blocks. Pick Sonnet or Haiku. Conversations are saved: "New chat", a list of past chats, "Copy answer". The process stays running, so follow-up answers come right away and remember the conversation; it closes after 10 minutes of silence.

Claude can create folders and files (scripts, for example) on your Desktop, in Documents and in Downloads: "make a Scripts folder on my desktop and put a script there that…". Its actions show as green chips. It can't delete or run anything.

The input works as you'd expect: Enter sends, Shift+Enter adds a line, Ctrl+A/C/X/V, mouse and Shift+arrow selection, Ctrl+arrows by word. Esc or a click outside hides it (the chat is kept). Requires an installed and signed-in [Claude Code](https://docs.claude.com/en/docs/claude-code). Without it, the rest of the notch works as usual.

### A file to the shelf or to Telegram

<img src="docs/img/pocket.png" alt="Dropping a file" width="420">

Drag a file toward the notch: it splits into two halves and follows the cursor. Left is "To the shelf", right is "To Telegram": Telegram Desktop comes forward with the Forward dialog and that file, and you pick the chat. No bot, no tokens; files go nowhere except your own Telegram.

### Calendar

Add one or more ICS links (Google Calendar's "Secret address in iCal format", Outlook's published calendar, etc.) and the notch reminds you 5 minutes before a meeting; click the island to join (Meet, Zoom, Teams links are recognized). The next meeting also replaces the date in the calm collapsed view. Recurring events (daily and weekly) and cancellations are handled.

```json
"calendars": ["https://calendar.google.com/calendar/ical/…/basic.ics"]
```

### Small things

- **Arrows** with the panel open: ↑/↓ switch tabs, ←/→ switch pages within a tab (CI, Pocket sections, Settings sections). While you're typing in a field, arrows move the cursor.
- **Esc** closes the expanded panel. The key is only captured while you opened the panel yourself.
- The notch hides during full-screen games and videos. Screenshot overlays (Win+Shift+S, ShareX, Lightshot) don't count as full screen.
- Launching the shortcut again expands the running notch.
- Drag the notch with the mouse to another monitor, to the top left / center / right, or to a screen edge. The right-click "Position" menu does the same.
- Right-click menu: Refresh now, Timer, Position, Settings, Config file, Quit.

---

## Settings

<img src="docs/img/settings.png" alt="Settings" width="560">

Click the gear in the panel. Settings are split into sections:

| Section | What's there |
|---|---|
| **Look** | Position, screen, left and right ears, language, color glow, live island, camera and mic dots, hide in full screen, expand on events, app notifications |
| **Tabs** | Turn each of the nine tabs on or off, and the sections inside Tools. A disabled tab does nothing at all: without CI/CD the notch never contacts GitHub |
| **GitHub** | On/off, organization or your account, repositories, how often to poll |
| **Claude** | One switch for everything Claude (for people who use ChatGPT, Antigravity or another tool): with it off, the sessions and Ask tabs, the limits ring and the Claude tile disappear. Below it: session hooks, allow from the notch, how long to wait, chat model |
| **Keys** | Click a row and press a new shortcut; Esc cancels, Backspace turns the shortcut off |
| **App** | Start with Windows, check for updates, clipboard history, keep awake, calendars, run setup again, open the config file, quit |

| Tabs | Keys |
|:--:|:--:|
| <img src="docs/img/settings-tabs.png" width="420"> | <img src="docs/img/settings-keys.png" width="420"> |

Everything is stored in `%APPDATA%\CiNotch\config.json`:

| Key | What it is | Default |
|---|---|---|
| `lang` | interface language: `en` or `ru` | your Windows language |
| `tabs` | enabled tabs: `ci`, `claude`, `ask`, `pulse`, `pocket`, `sys`, `media`, `dev`, `term` | all |
| `claude` | everything Claude-related on or off | `true` |
| `tools` | sections of Tools: `ports`, `conns`, `net`, `picker`, `tiles` | all |
| `show_routine` | show routine system connections | `false` |
| `sys_tiles` | System tiles in order: `claude`, `cpu`, `gpu`, `ram`, `vram`, `net`, `battery`, `disk`, `cores`, `procs`, `vpn`, `av`, `uptime` | first seven |
| `av_alerts` / `vpn_alerts` | islands for antivirus detections / VPN on and off | `true` / `true` |
| `anchor` | where the notch sits: `left`, `center`, `right`, `edge-left`, `edge-right` | `center` |
| `edge_y` | height on a screen edge, 0..1 | `0.4` |
| `org` | GitHub organization or user | — |
| `repos` | repositories; empty means those pushed to in the last 30 days (up to four) | `[]` |
| `git_username` | whose Credential Manager entries to try first | — |
| `poll_seconds` | how often to ask GitHub | `30` |
| `left` / `right` | ears: `media` / `claude`, `cpu`, `load`, `time`, `off` | `media` / `claude` |
| `ask_model` | `sonnet` or `haiku` | `sonnet` |
| `hotkey` | Ask Claude | `ctrl+shift+c` |
| `todo_hotkey` | Tasks | `ctrl+shift+t` |
| `mic_hotkey` | mute the microphone | `ctrl+alt+m` |
| `picker_hotkey` | eyedropper | `ctrl+alt+p` |
| `term_hotkey` | Terminal | `ctrl+alt+t` |
| `clip_hotkey` | clipboard picker | `ctrl+b` |
| `perm_wait` | seconds to wait for Allow/Deny before the terminal asks | `30` |
| `health` | Pulse addresses: `[{"name": "", "url": "https://…"}]`, up to five | `[]` |
| `calendars` | ICS links, up to five | `[]` |
| `widgets` | custom tiles: `[{"name", "cmd", "every"}]` | `[]` |
| `clipboard` | clipboard history | `true` |
| `clip_sync` | shared clipboard between your PCs | `false` |
| `clip_code` / `clip_peers` | the shared code (6+ characters) and the other PCs' names or IPs | — |
| `keep_awake` | keep the PC awake | `false` |
| `notes` | show other apps' notifications on the island | `false` |
| `updates` | check GitHub Releases for new versions | `true` |
| `island` | pop up for volume, brightness, downloads | `true` |
| `privacy` | camera and microphone dots | `true` |
| `monitor`, `peek`, `hide_fullscreen`, `glow`, `autostart` | screen and behavior | — |

Errors are written to `%APPDATA%\CiNotch\errors.log`.

---

## Security and tokens

There are no tokens in the code or the repository. Everything is read from your computer at request time and **never stored**.

**GitHub** (only when the CI/CD tab is on). The token is looked up in this order:
1. the `token` field in the config (empty by default);
2. the `GITHUB_TOKEN` or `GH_TOKEN` environment variable;
3. GitHub sign-ins in Windows Credential Manager (Git Credential Manager puts them there), entries for `git_username` first;
4. `git credential fill`, without any pop-up windows.

If GitHub rejects a token, the next one is tried. The token is only ever sent to `https://api.github.com/`. It needs read access to repositories and Actions (`repo` for private ones).

**Claude Code.** Limits come from three places:
- the Claude Code status line, if you connect it (see below);
- `claude -p` replies;
- a request to `api.anthropic.com` with the token already issued to you in `~/.claude/.credentials.json`. The token is only read: CiNotch doesn't refresh it, copy it or send it anywhere except Anthropic.

Without Claude Code the ring is grey with "—"; switch the right ear to CPU or the clock.

**Updates** are downloaded only from this repository's GitHub Releases and installed only if the SHA-256 matches the checksum file in the same release.

### Exact limits via the status line (optional)

Add this to `~/.claude/settings.json` (replace `<name>` with your user name):

```json
"statusLine": {
  "type": "command",
  "command": "C:/Users/<name>/AppData/Local/Programs/CiNotch/ci-notch.exe --statusline"
}
```

Claude Code then passes the percentages, reset times, session cost and context usage, and a "Sonnet · 5h 24% · week 41%" line appears at the bottom of the terminal. When Claude Code is closed, the notch shows the last saved values.

---

## Building

Requires [Rust](https://rustup.rs) (stable, MSVC).

```powershell
git clone <this repository>
cd CiNotch
cargo build --release
.\target\release\ci-notch.exe
```

For debugging:
- `--open [--page 0..3] [--settings | --media | --sys]` keeps the panel expanded;
- `--demo` mixes in a made-up running build;
- `--snapshot <folder> [--lang en]` renders every screen with made-up data (that's how the pictures in this README were made);
- `--diag` shows where the token was found (only its length is printed);
- `CINOTCH_LOG=<path>` writes a log.

Releases build themselves: a `v*` tag → GitHub Actions → `ci-notch.exe` and `ci-notch.exe.sha256` appear in Releases.

## License

[MIT](LICENSE)
