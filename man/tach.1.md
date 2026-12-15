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
: Color theme preset. One of `catppuccin-mocha` (default), `tokyo-night`, `nord`, `gruvbox`, `rose-pine`, `everforest`, or `ansi`.

`-i`, `--interval` *MS*
: Sampling interval in milliseconds (clamped to `200..=10000`; default `1000`).

`-t`, `--tab` *TAB*
: Initial tab to display. One of `overview`, `cpu`, `gpu` (aliases `npu`, `gpu-npu`), `io`, `processes`, or `sensors`.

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

`--include-fuse`
: Include `fuse.*` filesystems in disk usage telemetry.

`--include-loopback`
: Include loopback (`lo` / `lo0`) interfaces in network telemetry.

`--config` *PATH*
: Path to an alternate TOML configuration file.

`--completions` *SHELL*
: Generate shell completion scripts for *SHELL* to stdout and exit. Supported values: `bash`, `elvish`, `fish`, `power-shell` (alias `powershell`), `zsh`, `nushell`.

`-h`, `--help`
: Print help information and exit.

`-V`, `--version`
: Print version information and exit.

# INTERACTIVE CONTROLS

## Global

`1`–`6`, `Tab`, `Shift-Tab`
: Switch tabs (`Overview`, `CPU`, `GPU/NPU`, `Disk/Net`, `Processes`, `Sensors`).

`Space`
: Pause or resume telemetry sampling.

`+` / `=`, `-`
: Decrease or increase sampling interval by 200 ms (clamped to `200..=10000` ms).

`T`
: Cycle through built-in color theme presets.

`m`
: Toggle between mirrored dual-horizon and stacked I/O wave layouts.

`r`
: Force an immediate refresh (outside the `Processes` tab).

`?`, `h`
: Toggle the help overlay.

`q`, `Ctrl-C`
: Quit **tach**.

## Processes Tab (5)

`j` / `Down`, `k` / `Up`, `PgUp` / `PgDn`, `Home`
: Move row selection down, up, by page, or to top (mouse click and scroll wheel are also supported).

`/`
: Enter live filter mode (`Enter` keeps filter, `Esc` clears and exits).

`t`
: Toggle between process tree view and flat table view.

`s`
: Cycle sort column.

`c`, `M`, `p`, `n`, `d`
: Sort directly by CPU, Memory, PID, Name, or Disk I/O (repeat the active key to reverse sort order).

`r`, `R`
: Reverse sort direction.

`i`, `Enter`
: Toggle the process detail inspector panel.

`K`, `x`
: Open the PID-reuse-safe signal confirmation modal (`j`/`k` or `Up`/`Down` to choose signal, `Enter` to send, `Esc`/`q` to cancel).

## Sensors Tab (6)

`j` / `Down`, `k` / `Up`, `PgUp` / `PgDn`, `Home`
: Scroll sensor groups down, up, by page, or back to top (mouse scroll wheel is also supported).

# CONFIGURATION

By default **tach** reads `$XDG_CONFIG_HOME/tach/config.toml` (typically `~/.config/tach/config.toml`). A missing default config file is ignored and built-in defaults are used. All keys are optional:

- `theme` — string theme preset name
- `interval_ms` — integer milliseconds (clamped to `200..=10000`)
- `tab` — initial tab name or index (`1`–`6`)
- `mirrored` — boolean (`true` for dual-horizon I/O waves)
- `no_color` — boolean
- `include_fuse` — boolean
- `include_loopback` — boolean
- `history_len` — integer sample buffer length (clamped to `30..=600`, default `120`)

CLI flags override configuration file values.

# ENVIRONMENT

`NO_COLOR`
: When set and non-empty, disables ANSI color output.

`XDG_CONFIG_HOME`
: Overrides the base directory used to locate `tach/config.toml`.

# EXAMPLES

Launch with the Tokyo Night theme at a 500 ms interval:

    tach --theme tokyo-night --interval 500

Emit a single warmed JSON snapshot:

    tach --json

Stream five NDJSON snapshots:

    tach --jsonl --count 5

Install bash completions:

    tach --completions bash > ~/.local/share/bash-completion/completions/tach

# SEE ALSO

`btop(1)`, `htop(1)`, `retch(1)`

# LICENSE

GPL-3.0-or-later. Source code: https://github.com/l1a/tach
