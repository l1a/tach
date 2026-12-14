**tach** is a pure-Rust terminal system monitor combining `btop`-class system depth with smooth-scrolling 2x4 braille area waves, mirrored dual-horizon disk and network I/O charts, animated 1/8th-block glow bars, and borderless chrome.

Built on `retch-sysinfo` (live telemetry engine), `ratatui`, and `crossterm`, it provides dedicated tabs for Overview, CPU, GPU, Disk/Net, Processes (with PID-reuse-safe signaling), and Sensors, plus headless `--json` and `--jsonl` modes and seven color themes.
