# claude-term

A Windows terminal multiplexer written in Rust, built around Claude Code.
Tabs, splits and a PTY-backed terminal, plus live visibility into Claude sessions and their subagents,
and **sessions that survive closing the window** (a background daemon owns the shells, like tmux).

## Run

```powershell
.\run.ps1          # builds and runs the release build
```

Requires Rust (GNU toolchain) and a MinGW-w64 toolchain on PATH; `run.ps1` expects them at
`%USERPROFILE%\.cargo\bin` and `%USERPROFILE%\toolchains\winlibs\mingw64\bin`.

## Sessions survive the window

`claude-term.exe` is a window that attaches to a background daemon (`claude-term.exe --daemon`, started automatically).
The daemon owns every shell and a terminal emulator per pane. Closing the window only *detaches*: shells and Claude
sessions keep running, output produced meanwhile is kept, and the next window restores tabs, splits, screen,
scrollback and the agent overview. `Ctrl+Shift+Q` (twice) ends everything; `claude-term.exe --kill-daemon` does too.
The daemon listens on 127.0.0.1 only, protected by a random token in `%LOCALAPPDATA%\claude-term\daemon.json`.
Limits: restore is a screen snapshot (no re-wrapping of old scrollback; under a full-screen app only its screen is
restored); `ct ctl` commands issued while detached are dropped; only one window is attached at a time.

## Footprint

Release build: ~6 MB exe; window ~95 MB RAM at idle (~110 MB after 20k lines and several panes), session daemon
~20-30 MB, ~0.2% CPU idle. It renders with OpenGL (not wgpu: that alone cost ~250 MB), with vsync off and frames paced by
the app, and release builds use LTO + strip. Scrollback is 5k lines per pane. A slim stats strip in the agents panel
shows live CPU (60 s graph), RAM, claude-term's own memory and free disk.

## What it does

- **Terminal:** ConPTY shell panes, full VT emulation (`alacritty_terminal`), truecolor, 5k-line scrollback,
  mouse selection (drag / double-click word / triple-click line), copy & paste, scrolled-back indicator.
  Box-drawing and block characters are drawn procedurally so lines and Claude's logo are seamless.
- **Multiplexer:** tabs, side-by-side and stacked splits with draggable dividers, pane zoom, pane name tags.
- **Claude integration (automatic):** every pane gets a `claude` function that launches Claude Code with
  hooks and a short system prompt describing the terminal. Nothing is written to your Claude settings.
  - Agents panel: an animated pixel critter per session and per subagent (state: working / needs you / idle / done),
    with brief, current tool, elapsed time and tool-call count. The orchestrator sits on top and its subagents are
    laid out in a row beneath it. The lower half shows the project's git graph (branches, merges, tags, HEAD,
    uncommitted changes) when the project is a git repo.
  - A live feed window opens for every subagent, side by side in a strip under the parent pane.
  - "Needs you" banner + tab highlight when a permission prompt is waiting (`Ctrl+Shift+J` jumps to it).
- **For Claude to use** (on PATH inside the terminal as `ct`):
  `ct ctl run --name dev <cmd>` (side pane), `ct ctl split [h|v] [cmd]`, `ct ctl notify "msg"`, `ct ctl title "x"`.

## Shortcuts

| Keys | Action |
|---|---|
| Ctrl+Shift+T / N | New tab / new tab running Claude |
| Ctrl+Shift+D / E | Split side by side / stacked |
| Ctrl+Shift+A | Split running Claude |
| Ctrl+Shift+W | Close pane or feed |
| Ctrl+Shift+Z | Zoom focused pane |
| Ctrl+Shift+Q (twice) | Quit and end all sessions |
| Ctrl+Shift+O | Toggle agents panel |
| Ctrl+Shift+F | Toggle automatic subagent feeds |
| Ctrl+Shift+J | Jump to the agent that needs you |
| Ctrl+PgUp / PgDn | Previous / next tab |
| Alt+Arrows | Move between panes |

## How the Claude integration works

`src/integration.rs` creates a per-run directory in `%TEMP%\claude-term\<pid>` with a hooks `settings.json`
(passed via `claude --settings`), a system-prompt file, and an `init.ps1` that defines the `claude` wrapper.
Hook payloads are forwarded by `ct hook` into `events/<pane>.jsonl`, tailed by the app and applied to
sessions in `src/events.rs` (pure logic, unit-tested). Because Claude Code has no hook for some transitions
(e.g. rejecting a permission prompt), hook state is reconciled against what is on screen
(`Session::reconcile`). Claude subcommands (`claude mcp`, `claude update`, ...) pass through untouched.

## Tests and dev tools

```powershell
cargo test                       # layout, event handling, state reconciliation
$env:CLAUDE_TERM_DEV = 1         # enables test automation: ct ctl send|key|dump|shot|tab|split_h|...
tools\e2e.ps1                    # helpers to drive a running instance (off-screen, never steals focus)
```

In dev mode the window opens inactive and off-screen, and `ct ctl shot <file>` writes a PNG of the app's own frame.

## Not built yet

Saved/named layouts, command palette, config file / themes,
scrollback search, showing subagent reasoning text (only tool calls are shown).
