<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/l1a/tach/main/assets/brand/tach-banner-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/l1a/tach/main/assets/brand/tach-banner-light.svg" />
    <img alt="tach" src="https://raw.githubusercontent.com/l1a/tach/main/assets/brand/tach-banner-dark.svg" width="520" />
  </picture>
</p>

**tach** is a pure-Rust terminal system monitor with braille wave graphs, mirrored I/O horizons, and animated glow bars.

Combining `btop`-class system depth with smooth-scrolling 2×4 braille area waves, mirrored dual-horizon I/O charts, animated 3/8-height slim glow bars, and borderless chrome, `tach` is powered by `retch-sysinfo` (live telemetry engine, `default-features = false, features = ["live"]`).

## Demo

https://github.com/user-attachments/assets/1eedf2dd-28bf-45a8-a03b-b0014a4a8ca3

<p align="center">
  <img alt="tach Overview (tokyo-night theme)" src="https://raw.githubusercontent.com/l1a/tach/main/assets/brand/tach-overview.png" width="880" />
</p>

## Status

Current `v0.3.25` release of [tach](https://github.com/l1a/tach), built on published [`retch-sysinfo` `0.4.6`](https://crates.io/crates/retch-sysinfo) (`default-features = false, features = ["live"]`).

## Features

- **Unified Overview (`1`)**: Width-adaptive `CPU <model>` header + CPU wave + evenly balanced P/E-aware core grid (omitting unsupported `io` on macOS and showing `usr`/`sys`/`irq` on Windows), OS-accurate segmented Memory bar (`act`/`buf`/`cache`/`slab` on Linux, disjoint `app`/`wired`/`comp`/`cache` on macOS, `act`/`cache` on Windows) + ZRAM/Swap bar, GPU wave + slim VRAM meter/compact inline engine readout/D3cold status (with hybrid selection hysteresis and multi-GPU pinning via `G`/`overview_gpu`), aligned 8-column vertical axis rails across `CPU`/`Memory`/`Net` and `GPU`/`Disk`, labeled per-window Linux Pressure Stall Information (`psi(10s)`) on CPU/Memory/Disk headers, side-by-side mirrored Net TX/RX (`bps`/`Kbps`/`Mbps`/`Gbps`) with compact right-aligned Wi-Fi standard/signal/link-rate badge (omitting SSID) and Disk R/W (`B/s`/`KiB/s`/`MiB/s`) waves (following active NIC/disk pins), and top processes table.
- **CPU (`2`)**: Width-adaptive `CPU <model>` header, aggregate wave, OS-accurate breakdown bars (Linux 2×3 `User`/`System`/`IOWait`/`IRQ`/`Steal`/`Idle` folding `nice` into `User` and `softirq` into `IRQ`; macOS 2×2 `User`/`Nice`/`System`/`Idle`; Windows 2×2 `User`/`System`/`IRQ`/`Idle`), per-core matrix (`<N> logical`) with MHz and P/E badges, load average, uptime, RAPL power, right-aligned Linux CPU PSI (`psi(10/60/300s)` with per-window severity coloring), and a conditional mini Top Processes table when vertical space permits (`Enter` jumps to `5 Processes`).
- **GPU/NPU (`3`)**: Per-GPU utilization and VRAM waves, balanced multi-column full-bar engine grids for all reported/known engines (`GFX`, `Compute`, `Copy`, `Decode`, `Encode`, `Media`, `JPEG`, etc. — no summary collapse), clocks, temp, power, memory bus busy %, D3cold indicator, scrollable `GPU Processes` table (sortable by `GPU%`/`VRAM`/`CPU%`/`PID`/`COMMAND` with `Enter`/`i` jumping straight into the Process Inspector), live NPU utilization wave/telemetry, and battery telemetry.
- **Net/Disk (`4`)**: Consistent with `Overview` (Network left, Disk right): scrollable per-interface mirrored Net TX/RX in bits/sec with packet rates, errors, and link speed (plus native Wi-Fi link rows showing sanitized SSID, standard/band/channel/width, RX/TX link rates, and severity-colored dBm/% signal, and a compact right-aligned Wi-Fi header badge omitting SSID), scrollable per-device mirrored Disk R/W in bytes/sec with IOPS, `busy%`, labeled Linux I/O PSI (`psi(10/60/300s)`), and filesystem glow bars, plus per-NIC/per-disk wave pinning (`n`/`d`/click row/`Esc` or `net_interface`/`disk_device` config), scrollbars + overflow badges, `↑`/`↓`/`j`/`k`/`Ctrl-U`/`Ctrl-D`/wheel, and `←`/`→`/`[`/`]`/click to focus pane.
- **Processes (`5`)**: Process `CPU%` normalized to `0–100%` of total CPU capacity by default (Solaris mode, shared across `Overview`/`CPU` `Top Processes`, `GPU/NPU` `GPU Processes`, `Processes`, and Inspector) with live `I` toggle / `irix_mode` config for per-core Irix scaling (`0..=N×100%`, `IRIX` status chip); collapsible tree/flat views (`t`, `z`/`Z` fold subtrees with `[+N]` counts), live field/negation filter (`/` with `user:`/`u:`, `pid:`, `state:`/`s:`, `cmd:`/`name:`, and `!` negation), full column sorting across all visible columns (`PID`, `USER`, `S`, `CPU%`, width-gated `GPU%`, `MEM%`/`RSS`, `IO/s`, `UP`, `COMMAND` via click, `s`/`S`/`<`/`>`/`←`/`→`, `c`/`g`/`M`/`p`/`u`/`U`/`n`/`d`, and `r`/`R` to reverse — works in both table and inspector views), full-tab `rustnet`-style Process Inspector (`i`/`Enter`) backed by on-demand `retch_sysinfo::inspect_process` (identity with Linux `Unit`/`Container` badges, scheduling/CPU with total-CPU `GlowBar` + core-equivalent / Irix-ceiling context, memory/faults/OOM, disk I/O & FDs/handles, live per-process `Trend` sparklines for CPU/RSS/I/O, conditional `GPU` card with per-engine bars, conditional `Network & Sockets` card showing TCP/UDP endpoints/states, live per-process TCP TX/RX rate, sparkline trend, byte totals, RTT/retransmit/queue health (Linux), width-adaptive inline socket stats, deduplicated named Unix domain sockets (with server bound/abstract names and client peer paths on Linux/macOS, `(×N)` multiplicity, and collapsed unnamed counts), and explicit `(restricted)` / `(0 open)` / `(unavailable)` status plus an above-the-fold header `net` summary, lineage & direct-children subtree totals, paths & wrapped command line, expandable on-demand `Environment` viewer via `e` with sensitive values masked by default and `v` reveal/mask toggle, live `/` filtering of sockets & env without matching masked secrets, `y`/`Y` OSC 52 clipboard copy, 3-row continuity strip, vertical scrollbar + overflow badge, inspector-first `↑`/`↓`/`j`/`k`/`Ctrl-U`/`Ctrl-D`/`PgUp`/`PgDn`/wheel scrolling and `←`/`→`/`[`/`]` process switching), and PID-reuse-safe signaling (`K`/`x`).
- **Sensors (`6`)**: Grouped thermal readings with sparklines and thresholds, fan RPM glow bars, RAPL/hwmon power draw, and battery telemetry.
- **Headless modes**: `--json` (single warmed snapshot) and `--jsonl` (streaming NDJSON).
- **Shell completions, desktop integration & man page**: `--completions <bash|elvish|fish|power-shell|zsh|nushell>` (`powershell` alias accepted), Linux `.desktop` entry (`Terminal=true`) with scalable SVG and 256×256 PNG icons packaged across RPM/DEB/AUR/tarballs, and `man tach` (`man/tach.1`).
- **Config management CLI**: `--generate-config`, `--write-config [PATH]`, `--merge-config`, `--print-config` (supports `--json`), and `--check-config` (exits non-zero on errors or warnings, supports `--json`), including persistent defaults for `process_sort`, `process_sort_desc`, `process_tree`, `irix_mode`, `overview_gpu`, `net_interface`, and `disk_device`.
- **Tab-adaptive polling, eco mode & terminal lifecycle**: Skips `PROCESSES` and `GPU_PROCESSES` scans on tabs that do not display them (while keeping core wave series live and immediately refreshing on tab switch), sleeps event-driven when idle, captures only mouse button/wheel events (no hover-motion traffic), supports `--eco` / `--no-eco` / `eco_mode` (`E` live toggle, `[ECO]` chip) to disable all inter-sample animations and redraw strictly at the refresh interval, and sets dynamic `tach:<Tab>` terminal window titles saved and restored cleanly on exit.
- **Themes**: `none` (default — inherits terminal default background/foreground and automatically upgrades accents/glow ramps/sub-cell `GlowBar` tips to 24-bit RGB with light/dark ramp adaptation via OSC 4/10/11 palette probing on truecolor Unix and Windows Terminal/ConPTY terminals, falling back cleanly to 16-color ANSI), `catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox`, `rose-pine`, `everforest`, `ansi` (strict 16-color), external TOML theme files (`tach/themes/<name>.toml` or path), `include`/`include_optional`, `[colors]` overrides, OS-native live theme hot-reloading (`inotify` / `FSEvents` / `ReadDirectoryChangesW` via `notify`), and `NO_COLOR` / `--no-color`.

## Build & Run

```sh
cargo run --release
cargo run --release -- --theme tokyo-night --interval 500
cargo run --release -- --theme none
cargo run --release -- --json
cargo run --release -- --completions bash
man man/tach.1
```

## Configuration & Themes

By default `tach` reads `$XDG_CONFIG_HOME/tach/config.toml`. External theme files can be placed in `$XDG_CONFIG_HOME/tach/themes/<name>.toml` (flat color keys or a `[colors]` table), passed directly via `--theme /path/to/theme.toml`, set with `theme_file`, or pulled in with `include` / `include_optional` (for example, themes generated by Noctalia):

```toml
include_optional = "themes/noctalia.toml"
theme = "none" # fallback when optional include is absent

# Optional inline overrides (alias: [custom_theme])
# [colors]
# name = "my-theme"
# base = "catppuccin-mocha"
# accent = "#89dceb"
# bg = "reset"
```

CLI flags override configuration file values. Manage `config.toml` directly from the CLI:

```sh
tach --generate-config                 # print fully-commented defaults
tach --write-config                    # write defaults to default path (or pass PATH)
tach --merge-config                    # add missing options as comments without losing edits
tach --print-config                    # inspect include chain, effective settings, and warnings
tach --print-config --json             # machine-readable resolved configuration report
tach --check-config                    # validate config (non-zero exit on errors/warnings)
```

## Controls

- `1`–`6`: Switch tabs (`Overview`, `CPU`, `GPU/NPU`, `Net/Disk`, `Processes`, `Sensors`)
- `Space`: Pause / resume sampling
- `+` / `-`: Faster / slower sampling interval (`200 ms`–`10 s`)
- `I`: Toggle process `CPU%` scale (total CPU `0–100%` vs per-core Irix `0..=N×100%`)
- `E`: Toggle eco mode (redraw only at the refresh interval; `[ECO]` chip)
- `T`: Cycle theme
- `m`: Toggle mirrored dual-horizon / stacked I/O wave layout
- `G` / Click: Cycle / pin featured GPU on `Overview` (`Esc` or right-click resets to Auto)
- `n` / `d` / Click: Pin Network interface or Disk device wave on `Net/Disk` (right-click or `Esc` resets)
- Mouse: Click/wheel the tab bar or status bar hints/chips; click `Top Processes` rows/headers (`Overview`/`CPU`), double-click `GPU/NPU` or `Processes` rows to inspect, right-click to fold tree rows, and click Inspector `[Esc/i]` / `Environment` / `v reveal`
- `?` / `h`: Toggle tab-aware help overlay
- `q` / `Ctrl-C`: Quit

## Documentation

Full guides and reference documentation live in the [tach wiki](https://github.com/l1a/tach/wiki):

- [Getting Started](https://github.com/l1a/tach/wiki/Getting-Started) — installation across all channels, completions, and desktop integration
- [Views and Controls](https://github.com/l1a/tach/wiki/Views-and-Controls) — per-tab guide, Process Inspector, filtering, sorting, and keybindings
- [Configuration and Theming](https://github.com/l1a/tach/wiki/Configuration-and-Theming) — `config.toml` keys, includes, built-in presets, and external themes
- [Headless and JSON](https://github.com/l1a/tach/wiki/Headless-and-JSON) — `--json` / `--jsonl` automation, `jq` recipes, and pipeline hygiene
- [Troubleshooting](https://github.com/l1a/tach/wiki/Troubleshooting) — RAPL permissions, hybrid GPU badges, environment viewer, OSC 52, and macOS quarantine

## License

GPL-3.0-or-later
