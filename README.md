<div align="center">

# tmuxcanvas

**Every tmux session on every host, live on one zoomable canvas.**<br>
See at a glance which Claude Code agent needs you, and answer it without leaving the canvas.

![Linux](https://img.shields.io/badge/Linux-Wayland%20%7C%20X11-1f1f1f)
![Rust 1.89+](https://img.shields.io/badge/Rust-1.89%2B-1f1f1f)
![tmux 3.2+](https://img.shields.io/badge/tmux-3.2%2B-1f1f1f)

[Features](#features) · [Quick start](#quick-start) · [Keys and mouse](#keys-and-mouse) · [Status hook](#status-hook) · [Config](#config) · [Troubleshooting](#troubleshooting)

<img src="assets/screenshots/canvas.png" alt="The canvas: two hosts with four sessions each. Two agents are asking, in amber; others are running, done, or plain shells." width="100%">

</div>

tmuxcanvas finds the tmux sessions on your machine and on the hosts in `~/.ssh/config`, and shows each one as a live tile, grouped in a frame per host. A small Claude Code hook colors each tile by what its agent is doing.

It never edits your `tmux.conf` or ssh config, and quitting it leaves your sessions running.

## Features

### Answer agents from the canvas

Zoomed out, a tile becomes a card with the agent's status and its last reply. When an agent asks a question or wants permission, the card turns amber and shows the choices as buttons. Click one to answer.

<img src="assets/screenshots/answer.png" alt="Two amber cards: a question with three options, and a permission prompt for a shell command." width="100%">

### Watch a whole host

`Ctrl+Alt+F` fits one host on screen. You can see:

- **Subagents**: a count on the title bar, and each one's type and running time on the card.
- **Message links**: a line between sessions on the same host that have messaged each other, with a pulse for each new message.
- **Account usage**: the 5-hour and weekly Claude limits, with the time to reset.
- **"You should know" notes**: a badge when Claude Code's plugin of that name has something for you.

<img src="assets/screenshots/host.png" alt="One host's frame: usage bars in the header, a link between the docs and web tiles, and three subagents listed on the web card." width="100%">

### Zoom in to a real terminal

`Ctrl+Alt+W` flies to the next agent that needs you and opens the exact window and pane that is asking. Every tile is a full terminal: type, scroll, select, copy and open links in it, or make it full screen.

<img src="assets/screenshots/terminal.png" alt="A tile zoomed in to its live terminal, where Claude Code asks for permission to run a command." width="100%">

### Jump anywhere

`Ctrl+Alt+P` finds a session by name, most urgent first.

<div align="center"><img src="assets/screenshots/jump.png" alt="The jump picker listing eight sessions with host and status." width="70%"></div>

### And also

- **Docks** at the bottom edge show every session, laid out as on the canvas.
- **Toasts** tell you when an agent starts asking.
- **Your layout is saved**: tiles you move, resize or hide stay that way after a restart.
- **Sound-reactive background**: stars follow whatever this computer is playing, if [`cava`](https://github.com/karlstav/cava) is installed.

## Quick start

On Arch Linux:

```sh
sudo pacman -S --needed rustup tmux openssh xdg-utils && rustup default stable
cargo install --path crates/tc-app
tmuxcanvas
```

This puts `tmuxcanvas` in `~/.cargo/bin`. Every host you want to see needs tmux 3.2 or newer.

To add the icon and a launcher entry, run `assets/icon/install.sh` (needs `librsvg`).

Then click **Install status hook** in a host's frame header to get agent statuses from that host ([what it changes](#status-hook)).

On Hyprland, for example, to start it on a key and keep it on workspace 1:

```
bind = SUPER, T, exec, tmuxcanvas
windowrule = workspace 1 silent, class:tmuxcanvas
```

### Hosts

Hosts are the `Host` entries in `~/.ssh/config` without wildcards, plus localhost. The app uses your system `ssh`, so keys, the agent and ProxyJump work as usual.

- **Password or 2FA:** the host gets a banner with a "Connect" button, which opens a login tile. Log in, then type `exit`: the connection stays warm, and the host's frame appears.
- **Duplicate aliases:** aliases that log in as the same user on the same host and port share one tmux server, so only one is shown: the first one without a `RemoteCommand`, otherwise the first one listed.
- **Session size:** each session takes its tile's shape, as with any attached terminal, so whichever client you used last wins. Set `[session] fit_to_tile = false` to never resize sessions.

### Command line

| Flag | Does |
|---|---|
| `--config PATH` | Use another config file |
| `--snapshot OUT.png` | Render one frame to a PNG without opening a window, then exit |
| `--size WxH` | Snapshot size, default `1600x1000` |
| `--wait SECS` | Seconds to wait for sessions before the snapshot, default 3 |
| `--version`, `--help` | Print the version or the usage |

## Keys and mouse

The shortcuts below use the app modifier, `Ctrl+Alt` unless you change `[keys] modifier`. They work in full screen too. Press `Ctrl+Alt+/` in the app for this list. Every other key, including `F11`, goes to the focused tile.

| Key | Does |
|---|---|
| `Ctrl+Alt+W` | Go to the next agent that needs you: asking first, then exited. No keys are sent for you |
| `Ctrl+Alt+P` | Jump to a session by name |
| `Ctrl+Alt+Arrows` | Focus the neighboring tile |
| `Ctrl+Alt+Enter` | Zoom to the focused tile, or back out |
| `Ctrl+Alt+F` | Fit the current host; again to fit everything |
| `Ctrl+Alt+Shift+F` | Full screen on or off |
| `Ctrl+Alt+N` | New session: pick a host |
| `Ctrl+Alt+R` | Rename the focused session |
| `Ctrl+Alt+K` | Kill the selected sessions, or the focused one. Always asks first |
| `Ctrl+Alt+A` | Select every tile; again to clear |
| `Ctrl+Alt+M` | Menu for the focused tile |
| `Ctrl+Alt+B` | Show or hide the docks |
| `Ctrl+Alt+Shift+=` / `-` | Zoom the canvas in or out |
| `Ctrl+Alt+=` / `-` / `0`, or plain `Ctrl+=` / `-` / `0` | Terminal text bigger, smaller, reset |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy the selection, paste |

<details>
<summary><b>Mouse and touchpad</b></summary>

| Input | Does |
|---|---|
| Click a tile | Focus it |
| Click a card or a toast | Fly to that tile and focus it |
| Double-click a title bar | Zoom to the tile |
| Double-click a session name | Rename the session |
| Drag a title bar | Reorder the tile in its frame, or pull it out; drop it near its frame to snap back. A selected tile moves the whole selection |
| Drag a tile's corner | Resize it, or every selected tile |
| `Ctrl+Alt`+drag | Resize all tiles together |
| Drag on empty canvas | Select tiles |
| Middle-drag | Pan |
| Wheel over the focused tile | Scroll that session's tmux history |
| Wheel elsewhere, or a horizontal swipe | Pan |
| `Ctrl`+wheel, or a touchpad pinch (Wayland only) | Zoom at the pointer |
| Drag inside a terminal | Select text, copied on release (when tmux mouse mode is off) |
| `Shift`+drag inside a terminal | Select text even when the program uses the mouse |
| Double-click / triple-click in a terminal | Select a word / a line |
| Middle-click in a terminal | Paste |
| `Ctrl`+click on a link | Open it with `xdg-open` |
| Click a window tab | Switch that tmux window, in your other terminals too |
| Right-click | Menu |
| `×` on a tile | Hide it. It stays in its host's dock, dimmed; click it there to bring it back |

The docks also show when the pointer reaches the bottom edge, when an agent starts asking, or when the canvas moves. They hide 3 s after the pointer leaves.

</details>

## Status hook

| Status | Means |
|---|---|
| **Asking** | A question or a permission prompt is waiting for you |
| **Agent exited** | The agent crashed or was killed mid-turn |
| **Running** | It is running a shell command |
| **Working** | It is thinking or using another tool |
| **Done** | Its turn is over |

A session with several agents shows its most urgent one, in the order above. An asking agent also raises a toast unless its tile is focused. Alerts are in-app only: there are no desktop notifications.

### Install

1. Click **Install status hook** in the host's frame header, or right-click the header.
2. Review the exact change to `~/.claude/settings.json` on that host.
3. Confirm.

The merge keeps your other hooks and settings, and installing twice changes nothing. The first install saves the original as `settings.json.tmuxcanvas-bak` and never overwrites it. If `settings.json` isn't valid JSON, the app refuses and writes nothing. When the app ships a newer script, the button reads **Update status hook**.

<details>
<summary><b>What it installs and how it works</b></summary>

Three POSIX `sh` scripts go in `~/.claude/hooks/` on the host. They need no `jq` and always exit 0.

| Script | Does |
|---|---|
| `tmuxcanvas-status.sh` | Runs on Claude Code hook events and writes the status, task and subagents as tmux options on its own pane |
| `tmuxcanvas-statusline.sh` | Wraps your `statusLine` command to record account usage. Your own status line still runs and shows as before |
| `tmuxcanvas-notes.sh` | Started by the app every 3 s. Reads the "You should know" plugin's store file |

Other Claude config folders named `~/.claude-*` that hold a `settings.json` get the hooks too.

The app reads the options from its once-a-second tmux poll. A status only counts while the pane is running Claude Code, and it changes only when a hook event arrives; focusing a tile never changes it.

| Claude Code event | Status |
|---|---|
| UserPromptSubmit, PostToolUse, PostToolUseFailure, SessionStart after auto-compact | Working |
| PreToolUse for Bash | Running |
| PreToolUse for AskUserQuestion, PermissionRequest, Notification for a permission prompt | Asking |
| Stop, Interrupt (Esc or a denied prompt), Notification for idle input | Done |
| SessionStart for a new, resumed or cleared session, SessionEnd | Cleared until the next prompt |

SubagentStart and SubagentStop update the subagent list.

</details>

## Config

The config file is `$XDG_CONFIG_HOME/tmuxcanvas/config.toml`, or `~/.config/tmuxcanvas/config.toml`.
Every key is optional.
A missing file means all defaults.
A bad value falls back to its default, and the app prints a warning to stderr and the log as `tmuxcanvas: <warning>`. A broken file never stops the app.

<details>
<summary><b>Full schema, with the defaults</b></summary>

```toml
[font]
terminal = "monospace"          # font family
# size = 16                     # optional, 6 to 48: text px at 100% zoom for a new default-size session.
#                               # Unset: the text size follows the tile size.

[theme]
# Colors are "#RRGGBB" or "#RRGGBBAA". Keys: void, grid, surface, line, text, muted, ink,
# raised, hover, edge, soft, faint, asking, running, working, done, error, term_bg,
# term_fg, and ansi (a list of 16 colors).
void = "#000000"
grid = "#101010"
surface = "#0A0A0A"
line = "#1F1F1F"
text = "#EDEDED"
muted = "#8A8A8A"
ink = "#000000"                 # text on a status-coloured fill
raised = "#141414"
hover = "#161616"
edge = "#2A2A2A"
soft = "#A8A8A8"
faint = "#6B6B6B"
asking = "#E8A93B"
running = "#A47CFF"
working = "#E6E6E6"
done = "#2FBF71"
error = "#E5484D"
term_bg = "#050505"
term_fg = "#D7DAE0"
ansi = [
  "#1A1C20", "#E5484D", "#2FBF71", "#E8A93B", "#4C8DFF", "#A47CFF", "#4CC9D9", "#C9CCD1",
  "#4A4F57", "#FF6B6F", "#5BD68F", "#F5C25F", "#7AA9FF", "#C0A3FF", "#7FDDE8", "#EDEDEF",
]

[keys]
modifier = "Ctrl+Alt"           # names joined with +: ctrl (or control), alt, shift, super (or logo, win)

[hosts]
exclude = []                    # ssh aliases to leave out: exact names, or a prefix ending in *, e.g. ["github.com", "aur.*"]

[session]
# new_command = "claude"        # optional: what a session the app creates runs; unset or empty: a plain shell
new_cols = 200                  # size of sessions the app creates, 20 to 1000
new_rows = 50                   # 5 to 500
fit_to_tile = true              # sessions take their tile's shape (same columns, rows to fill it);
                                # false: tiles never resize a session and letterbox it instead

[motion]
reduce_motion = false           # true makes every animation instant and still, and the background ignores sound

[ssh]
connect_timeout = 5             # seconds, 1 to 60

[gpu]
prefer = "low-power"            # or "high-performance" to use a laptop's discrete GPU
```

</details>

## Copy and tmux

With tmux mouse mode on, select with the mouse as usual. tmux sends the text over OSC 52 and it lands in your clipboard, with no Shift needed.
With tmux mouse mode off, the app does its own selection and copies on release.

tmux's default `set-clipboard external` already sends tmux's own selections to the clipboard.
Add `set -g set-clipboard on` to your `tmux.conf` if you also want apps running inside tmux (for example vim or Claude Code) to copy to your clipboard.
If a host has `set-clipboard off`, the app shows a one-time hint.

## Restart and upgrade

Your tmux sessions are untouched by quitting or restarting the app. The app saves the canvas between runs: each tile's place, size and hidden state, and the camera.

<details>
<summary><b>How the saved layout works</b></summary>

The file is `$XDG_STATE_HOME/tmuxcanvas/layout.toml`, or `~/.local/state/tmuxcanvas/layout.toml` when that variable is unset. A run started with `--local-socket NAME` uses `layout-NAME.toml` instead.

Tiles are matched by host and session name, not by tmux id, so a restarted tmux server with the same names puts each tile back in its place.

A session that ends while the app runs loses its saved place. If a tmux server stops or a host goes offline, its places are kept.

Hidden tiles stay hidden after a restart, but only for sessions that were there when the host connected. A session you create later is never hidden.

Focus, selection, full screen and text size are not saved.

If the saved camera shows no tiles once every host has answered, the app fits everything instead.

If the layout file is broken, the app renames it to `layout.toml.bad`, starts with the default layout and prints a warning. To reset the layout, delete the file while the app is closed.

Replacing the binary while the app runs is safe: the running copy keeps working, and you start the new one when you like.

</details>

## Troubleshooting

- **Logs:** the default level is `warn`; set `RUST_LOG=info` for more. When started from a key bind or a launcher, the log goes to `~/.local/state/tmuxcanvas/tmuxcanvas.log` (under `$XDG_STATE_HOME` if set), trimmed to its last 1 MiB at each start.
- **Pinch causes trouble:** set `TMUXCANVAS_NO_PINCH=1` to turn off the pinch listener.
- **Background stays dark:** install `cava` (tested with 1.0). Without it, the app says so once at start. `reduce_motion = true` also turns the stars off.

## Development

```sh
cargo build --release    # target/release/tmuxcanvas
scripts/check.sh         # format, clippy and tests; needs a GPU
scripts/perf.sh          # idle memory and CPU with 20 sessions, against 150 MB and 3 % of one core
```

`scripts/perf.sh` runs on Hyprland, and needs a running tmuxcanvas closed first. The canvas redraws 10 times a second when nothing else moves, and 30 times a second while the background shows sound.
