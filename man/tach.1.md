# NAME

tach - pure-Rust terminal system monitor with braille wave graphs, mirrored I/O horizons, and animated glow bars

# SYNOPSIS

**tach** \[*OPTIONS*\]

**tach** **\-\-completions** *SHELL*

# DESCRIPTION

**tach** is a pure-Rust terminal system monitor combining `btop`-class system depth with smooth-scrolling 2x4 braille area waves, mirrored dual-horizon disk and network I/O charts, animated 3/8-height slim glow bars, and borderless chrome.

All live system telemetry and PID-reuse-safe process signaling are provided by `retch-sysinfo` (`default-features = false, features = ["live"]`).

# OPTIONS

`--theme` *THEME*
: Built-in color theme preset (`none` default, `catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox`, `rose-pine`, `everforest`, or `ansi`), an external theme name under `$XDG_CONFIG_HOME/tach/themes/<name>.toml`, or a path to a `.toml` theme file. `none` inherits the terminal's default background and foreground colors while probing the terminal's palette via OSC 4/10/11 on truecolor Unix and Windows Terminal/ConPTY terminals to derive 24-bit HSL glow ramps and light/dark ramp direction (falling back to 16-color ANSI when unavailable; `ansi` stays strictly 16-color).

`-i`, `--interval` *MS*
: Sampling interval in milliseconds (clamped to `200..=10000`; default `1000`).

`-t`, `--tab` *TAB*
: Initial tab to display. One of `overview`, `cpu`, `gpu` (aliases `npu`, `gpu-npu`), `io` (aliases `net`, `disk`, `net-disk`, `disk-net`), `processes`, or `sensors`.

`--json`
: Emit a single warmed JSON telemetry snapshot (`hardware` and `snapshot` keys) to stdout and exit without entering raw terminal mode. Conflicts with `--jsonl`.

`--jsonl`
: Stream newline-delimited JSON snapshots continuously to stdout without entering raw terminal mode.

`--count` *N*
: Maximum number of snapshots to emit in `--jsonl` mode. Requires `--jsonl`.

`--no-color`
: Disable ANSI colors. Also enabled automatically when `NO_COLOR` is set and non-empty.

`--stacked`
: Render Network and Disk I/O waves stacked rather than mirrored dual-horizon. Conflicts with `--mirrored`.

`--mirrored`
: Render Network and Disk I/O waves as mirrored dual-horizon panels (default).

`--eco`
: Enable eco mode: redraw only on each refresh interval (disabling smooth braille wave scrolling, bar transitions, and Y-axis scale easing) to minimize CPU and remote terminal traffic.

`--no-eco`
: Disable eco mode (overrides `eco_mode = true` in `config.toml`).

`--include-fuse`
: Include `fuse.*` filesystems in disk usage telemetry.

`--include-loopback`
: Include loopback (`lo` / `lo0`) interfaces in network telemetry.

`--config` *PATH*
: Path to an alternate TOML configuration file.

`--generate-config`
: Print a fully-commented default `config.toml` to stdout and exit.

`--write-config` \[*PATH*\]
: Write the default `config.toml` to *PATH*, `--config`, or `$XDG_CONFIG_HOME/tach/config.toml` (creating parent directories and overwriting any existing file).

`--merge-config`
: Insert commented default blocks for any missing options into the existing config file (`--config` or default path), placing new top-level keys above the first active `[table]` header. Creates the full default config if missing. Safe to re-run (idempotent).

`--print-config`
: Print the resolved config path, include chain, effective settings, theme search directories, and warnings without launching the TUI. Supports `--json` for machine-readable output.

`--check-config`
: Validate the active configuration file and CLI options, exiting non-zero on any error or warning (including unknown keys, typo suggestions, invalid tabs, or out-of-range numeric values). Supports `--json` on success.

`--completions` *SHELL*
: Generate shell completion scripts for *SHELL* to stdout and exit. Supported values: `bash`, `elvish`, `fish`, `power-shell` (alias `powershell`), `zsh`, `nushell`.

`-h`, `--help`
: Print help information and exit.

`-V`, `--version`
: Print version information and exit.

# INTERACTIVE CONTROLS

## Global

`1`–`6`, `Tab`, `Shift-Tab`
: Switch tabs (`Overview`, `CPU`, `GPU/NPU`, `Net/Disk`, `Processes`, `Sensors`).

`Space`
: Pause or resume telemetry sampling.

`+` / `=`, `-`
: Decrease or increase sampling interval by 200 ms (clamped to `200..=10000` ms).

`I`
: Toggle process `CPU%` scaling between total-CPU mode (`0–100%` of all logical cores, default Solaris mode) and per-core Irix mode (`0..=N×100%`, showing an `IRIX` status-bar chip on views displaying process CPU%).

`E`
: Toggle eco mode (`[ECO]` status-bar chip), redrawing only at the refresh interval instead of running inter-sample animations.

`T`
: Cycle through built-in color theme presets (and back to any active custom or external theme).

`m`
: Toggle between mirrored dual-horizon and stacked I/O wave layouts (Overview and Net/Disk tabs).

`G`
: Cycle or pin the featured GPU on `Overview` (when multiple GPUs exist; click the GPU panel on `Overview` to cycle, `Esc` or right-click resets to Auto).

`r`
: Force an immediate refresh (outside the `Processes` tab).

`?`, `h`
: Toggle the tab-aware help overlay for the current tab or view.

`q`, `Ctrl-C`
: Quit **tach**.

## Overview (1) & CPU (2)

Click GPU panel (Overview, multi-GPU)
: Cycle or pin the featured GPU (right-click or `Esc` resets to Auto).

Click `Top Processes` row / header
: Clicking a `Top Processes` row on `Overview` or `CPU` jumps to `Processes` and opens the Process Inspector for that PID (clearing any blocking filter); clicking the header jumps to `Processes`.

Right-click `Net` / `Disk` wave header (Overview)
: Unpin an active network interface or disk device wave back to aggregate view.

## GPU/NPU Tab (3)

`j` / `Down`, `k` / `Up`, `PgUp` / `PgDn`, `Ctrl-U` / `Ctrl-D`, `Home` / `End`
: Select rows in the `GPU Processes` table when active GPU processes are reported (mouse click and scroll wheel are also supported).

`s` / `>` (`S` / `<`), `Left` / `Right`, `R`
: Cycle or reverse the `GPU Processes` sort column (`GPU%`, `VRAM`, `CPU%`, `PID`, `COMMAND`). Click any sortable column header directly.

`Enter`, `i`
: Jump to `Processes` and open the Process Inspector for the selected GPU process (double-clicking a row also inspects it; clears any active process filter if it hides that PID).

## Net/Disk Tab (4)

`j` / `Down`, `k` / `Up`, `PgUp` / `PgDn`, `Ctrl-U` / `Ctrl-D`, `Home` / `End`
: Scroll the focused overflowing pane (`Interfaces`, `Devices`, or `Filesystems`). Mouse hover scrolling targets the pane under the cursor directly.

`Left` / `Right`, `[` / `]`, or click
: Switch scroll focus between `Interfaces`, `Devices`, and `Filesystems`. When multiple panes overflow, the focused pane's scroll badge displays a leading dot (`●`).

`n` / `d` / click row or wave header / right-click / `Esc`
: Cycle or toggle pinning of a specific network interface (`n` or click the `Network` wave header) or disk device (`d` or click the `Disk I/O` wave header) to drive the wave panels (and `Overview`). Wi-Fi interfaces display a third row with sanitized SSID, PHY standard, band/channel/width, RX/TX rates, and severity-colored signal (`dBm`/`%`), while the compact `Net` / `Network` wave headers show signal, speed, and standard without SSID (suppressed when an active physical wired NIC is present or pinned). Click an interface or device row to toggle its pin, right-click the wave header or pane to unpin back to aggregate view, or press `Esc` to reset both.

## Processes Tab (5)

`j` / `Down`, `k` / `Up`, `PgUp` / `PgDn`, `Ctrl-U` / `Ctrl-D`, `Home` / `End`
: Move row selection down, up, by half-page/page, or to top/bottom in the table (mouse click selects, double-click opens the Inspector, and scroll wheel scrolls). When the Process Inspector is open, these keys scroll the inspector data pane directly (`Left`/`Right`, `[`/`]`, or clicking/wheeling the 3-row continuity strip switch processes; clicking `[Esc/i]` or right-clicking closes the Inspector, clearing any active inspector filter first).

`/`
: Enter live filter mode (`Enter` keeps filter, `Esc` clears and exits; clicking a kept filter bar clears it). In the process table, supports whitespace-separated AND tokens, `!` negation, and field prefixes `user:`/`u:`, `pid:`, `state:`/`s:`, and `cmd:`/`name:` (unrecognized `:` tokens match literal text). Inside the Process Inspector, filters `Network & Sockets` rows and `Environment` variables (masked secret values are never matched until revealed with `v`).

`t`
: Toggle between process tree view and flat table view.

`z`, `Z`
: In unfiltered process tree view, `z` (or right-clicking a branch or child row; leaves fold their parent) collapses or expands the selected parent row's subtree (showing `▸ ... [+N]`), and `Z` toggles collapsing or expanding all parent subtrees.

`s` / `>` (`S` / `<`), `Left` / `Right`
: Cycle sort column forward or backward across all table columns (`PID`, `USER`, `S`, `CPU%`, `GPU%`, `MEM%`/`RSS`, `IO/s`, `UP`, `COMMAND`). `GPU%` appears automatically at terminal widths `>= 96` when GPU processes are reported (or when selected with `g`). Click any column header to sort directly; `s`/`S`/`<`/`>` also work while the Process Inspector is open.

`c`, `g`, `M`, `p`, `u`, `U`, `n`, `d`
: Sort directly by CPU, GPU, Memory, PID, User, Uptime, Name, or Disk I/O (repeat the active key to reverse sort order; works in both table and inspector views).

`r`, `R`
: Reverse sort direction (works in both table and inspector views).

`i`, `Enter`
: Toggle the full-tab process detail inspector (`Esc`, `i`, or `Enter` closes it; `Enter` on `Overview` or `CPU` jumps to `Processes`). Displays identity (including Linux `Unit` and `Container` badges when present), scheduling/CPU, memory/faults/OOM, disk I/O and open FDs/handles, live per-process `Trend` sparklines for CPU/RSS/I/O, conditional `GPU` and `Network & Sockets` cards (active TCP/UDP sockets, live per-process TCP TX/RX rate/trend/totals/RTT/retransmits/queues on Linux, inline width-adaptive per-socket stats, deduplicated named Unix domain sockets with server/peer paths and `(×N)` multiplicity on Linux/macOS, collapsed unnamed Unix socket count, and explicit `(restricted)` / `(0 open)` / `(unavailable)` states with an above-the-fold header `net` summary), lineage, paths/command line, and a collapsed `Environment` prompt.

`e`, `v`
: Inside the Process Inspector, `e` (or clicking the `Environment` heading) toggles the on-demand environment viewer (fetched once per open via PID-reuse-safe `inspect_process_env`, never polled automatically or emitted in `--json`/`--jsonl`, and automatically cleared on close, tab switch, or process switch). Sensitive values are masked by default; `v` (or clicking `v reveal` / `v mask` on the heading) toggles revealing or re-masking them.

`y`, `Y`
: Inside the Process Inspector, copy the command line (`y`) or a compact metadata summary (`Y`: PID, name, user, optional unit/container/cwd, and command line; never environment variables) to the system clipboard via an OSC 52 terminal escape sequence.

`K`, `x`
: Open the PID-reuse-safe signal confirmation modal (`j`/`k`, `Up`/`Down`, scroll wheel, or click to choose signal; `Enter` to send; `Esc`/`q`, right-click, or click outside to cancel).

## Mouse Shortcuts

The top 2-row tab bar supports clicking either row to switch tabs and scrolling the wheel to cycle tabs. Status bar hints and active mode chips (`[PAUSED]`, `[ECO]`, `[IRIX]`, `[STACKED]`) are clickable where unambiguous. Clicking or right-clicking the Help overlay dismisses it, and mouse events are swallowed while Help or Signal modals are open.

## Sensors Tab (6)

`j` / `Down`, `k` / `Up`, `PgUp` / `PgDn`, `Ctrl-U` / `Ctrl-D`, `Home` / `End`
: Scroll sensor groups down, up, by page, or back to top/bottom (mouse scroll wheel is also supported).

# CONFIGURATION

By default **tach** reads `$XDG_CONFIG_HOME/tach/config.toml` (typically `~/.config/tach/config.toml`). A missing default config file is ignored and built-in defaults are used. While running in interactive mode (with color enabled), **tach** watches its config, include, and external theme file parent directories via OS-native notifications (`inotify` on Linux, `FSEvents` on macOS, `ReadDirectoryChangesW` on Windows) and hot-reloads theme changes live without polling (atomic renames and direct edits alike, debounced with bounded retry on transient writes; manual `T` preset previews are never overridden). All keys are optional:

- `theme` — built-in preset name (including `none`), `custom`, external theme name under `tach/themes/`, or `.toml` path
- `theme_file` — path to an external TOML theme file (relative paths resolve against the declaring config file)
- `include` — required TOML file path or array of paths merged before this file (relative paths resolve against the including file)
- `include_optional` — optional TOML file path or array of paths merged before this file (missing files are skipped silently; invalid files still error)
- `[colors]` (alias `[custom_theme]`) — optional semantic color overrides (`name`, `base`, and any of `bg`, `surface`, `fg`, `fg_muted`, `fg_dim`, `rule`, `accent`, `cpu`, `cpu_sys`, `cpu_iowait`, `mem_active`, `mem_cached`, `mem_buffers`, `mem_slab`, `mem_zram`, `gpu`, `vram`, `net_rx`, `net_tx`, `disk_r`, `disk_w`, `good`, `warn`, `crit`, `selection_bg`, `selection_fg`)
- `interval_ms` — integer milliseconds (clamped to `200..=10000`)
- `tab` — initial tab name or index (`1`–`6`; accepts `net/disk`, `net-disk`, `disk/net`, `disk-net`, `net`, `disk`, `io`)
- `mirrored` — boolean (`true` for dual-horizon I/O waves)
- `no_color` — boolean
- `include_fuse` — boolean
- `include_loopback` — boolean
- `history_len` — integer sample buffer length (clamped to `30..=600`, default `120`)
- `process_sort` — default sort column on `Processes` (`pid`, `user`, `state`, `cpu`, `gpu`, `memory`, `disk_io`, `uptime`, `name`)
- `process_sort_desc` — boolean overriding the default sort direction for `process_sort`
- `process_tree` — boolean starting the `Processes` tab in tree view
- `irix_mode` — boolean showing per-core process `CPU%` (`0..=N×100%`) instead of total CPU (`0–100%`, default `false`)
- `eco_mode` — boolean redrawing only on each refresh interval without inter-sample animations (`false` default)
- `overview_gpu` — featured GPU on `Overview` (`auto`, adapter index, card ID, or name substring)
- `net_interface` — pin Network waves to one interface name (`all` for aggregate)
- `disk_device` — pin Disk I/O waves to one device name (`all` for aggregate)

CLI flags override configuration file values.

# ENVIRONMENT

`NO_COLOR`
: When set and non-empty, disables ANSI color output.

`XDG_CONFIG_HOME`
: Overrides the base directory used to locate `tach/config.toml` and `tach/themes/`.

# EXAMPLES

Launch with the Tokyo Night theme at a 500 ms interval:

    tach --theme tokyo-night --interval 500

Run in eco mode over SSH with 2-second updates:

    tach --eco --interval 2000

Inherit the terminal's default background and foreground colors:

    tach --theme none

Load an external TOML theme file (e.g. generated by Noctalia):

    tach --theme ~/.config/tach/themes/noctalia.toml

Emit a single warmed JSON snapshot:

    tach --json

Stream five NDJSON snapshots:

    tach --jsonl --count 5

Install bash completions:

    tach --completions bash > ~/.local/share/bash-completion/completions/tach

Generate, inspect, or validate configuration:

    tach --generate-config
    tach --merge-config
    tach --print-config --json
    tach --check-config

# SEE ALSO

`btop(1)`, `htop(1)`, `retch(1)`

# LICENSE

GPL-3.0-or-later. Source code: https://github.com/l1a/tach
