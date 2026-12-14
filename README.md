# tach

**tach** is a pure-Rust terminal system monitor with braille wave graphs, mirrored I/O horizons, and animated glow bars.

Combining `btop`-class system depth with smooth-scrolling 2×4 braille area waves, mirrored dual-horizon I/O charts, animated 3/8-height slim glow bars, and borderless chrome, `tach` is powered by `retch-sysinfo` (live telemetry engine, `default-features = false, features = ["live"]`).

## Status

Initial `v0.1.0` release of [tach](https://github.com/l1a/tach), built on published [`retch-sysinfo` `0.3.2`](https://crates.io/crates/retch-sysinfo) (`default-features = false, features = ["live"]`).

## Features

- **Unified Overview (`1`)**: CPU wave + P/E-aware core grid, segmented Memory + ZRAM/Swap bar, GPU wave + slim VRAM meter/compact inline engine readout/D3cold status, side-by-side mirrored Net TX/RX and Disk R/W waves, and top processes table.
- **CPU (`2`)**: Breakdown waves (user/sys/iowait), per-core matrix with MHz and P/E badges, load average, uptime, and RAPL power.
- **GPU/NPU (`3`)**: Per-GPU utilization and VRAM waves, per-engine utilization breakdown (`GFX`, `Compute`, `Copy`, `Video`, etc.), clocks, temp, power, memory bus busy %, D3cold indicator, live NPU utilization wave/telemetry, and battery telemetry.
- **Disk/Net (`4`)**: Per-device mirrored Disk R/W with IOPS and `busy%`, filesystem glow bars, per-interface mirrored Net TX/RX with packet rates, errors, and link speed.
- **Processes (`5`)**: Tree/flat views (`t`), live filter (`/`), column sorting (`s`/`c`/`M`/`p`/`n`/`d`, `r` to reverse), detail inspector (`i`/`Enter`), and PID-reuse-safe signaling (`K`/`x`).
- **Sensors (`6`)**: Grouped thermal readings with sparklines and thresholds, fan RPM glow bars, RAPL/hwmon power draw, and battery telemetry.
- **Headless modes**: `--json` (single warmed snapshot) and `--jsonl` (streaming NDJSON).
- **Shell completions & man page**: `--completions <bash|elvish|fish|power-shell|zsh|nushell>` (`powershell` alias accepted) and `man tach` (`man/tach.1`).
- **Themes**: `catppuccin-mocha` (default), `tokyo-night`, `nord`, `gruvbox`, `rose-pine`, `everforest`, `ansi` (plus `NO_COLOR` / `--no-color`).

## Build & Run

```sh
cargo run --release
cargo run --release -- --theme tokyo-night --interval 500
cargo run --release -- --json
cargo run --release -- --completions bash
man man/tach.1
```

## Controls

- `1`–`6`: Switch tabs (`Overview`, `CPU`, `GPU/NPU`, `Disk/Net`, `Processes`, `Sensors`)
- `Space`: Pause / resume sampling
- `+` / `-`: Faster / slower sampling interval (`200 ms`–`10 s`)
- `T`: Cycle theme
- `m`: Toggle mirrored dual-horizon / stacked I/O wave layout
- `?` / `h`: Toggle help overlay
- `q` / `Ctrl-C`: Quit

## License

GPL-3.0-or-later
