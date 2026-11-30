# Performance engineering notes

## Target machine

- Intel Core i3-2370M, 2 cores / 4 threads, 4 GiB RAM.
- Display PCI ID `8086:0116` suggests Intel HD Graphics 3000; active Mesa/EGL
  driver and acceleration path still need a direct runtime query.

## Current implementation

- The headless calloop loop waits on the Wayland display fd and control channel;
  it retains a 50 ms bound to retry blocked client flushes.
- The nested loop now waits on calloop readiness from Wayland, IPC and Winit
  sources rather than waking on a fixed 16 ms timer. The headless loop keeps a
  50 ms retry bound for blocked socket flushes.
- The nested renderer now tracks scene damage with Smithay and passes damaged
  regions to EGL. When the backend reports no usable buffer age, Smithay
  requests a complete redraw for correctness.
- GitHub CI has built and tested the workspace, but it is not a runtime
  performance measurement for the target laptop.

## Lite edition (v0.2.0)

Measured on the target laptop (i3-2370M, 4 GB, Arch, Mesa) on 2026-11-30,
x86_64, stripped binaries. The lite edition cannot run inside a desktop, so
its memory was measured with two measurement-only builds of the same code:
lite plus `headless` (Veyron alone, no GPU) and lite plus `nested` (loads
Mesa/EGL like the standalone session does). Each run starts the compositor,
waits 3 s, samples for 10 s idle, then opens one kitty window and samples
again (`/proc/<pid>/status`, `smaps_rollup` and `stat`).

| | Full (`--release`) | Lite (`--profile release-lite --no-default-features`) |
|---|---|---|
| `veyron` binary | 9,637,864 bytes | 2,950,224 bytes (-69%) |
| `veyronctl` | 652,064 bytes | not built |
| Normal dependency crates (`cargo tree -e normal`) | 171 | 121 |
| Idle RSS / PSS without GPU (headless) | 11,984 / 8,019 KiB | 8,424 / 4,464 KiB |
| Threads without GPU | 2 | 1 |
| Idle RSS / PSS with Mesa/EGL (nested) | 59,736 / 41,553 KiB | 55,440 / 37,361 KiB |
| RSS with one kitty window (nested) | 62,188 KiB | 55,828 KiB |
| CPU while idle (nested, 10 s) | 0 ticks | 0 ticks |

Most of the remaining memory is the GPU driver, not Veyron. The headless
runs wake every 50 ms by design (flush retries), which is why they show 2-3
ticks per 10 s; the standalone lite session has no timer at all once the
2 s configuration poll is gone.

Lite release profile, same code, measured build by build:

| `opt-level` | LTO | Binary | Peak compiler RSS (`-j2`) | Build time |
|---|---|---|---|---|
| `s` | thin | 3,812,696 bytes | 1,041,584 KiB | 84 s (warm deps) |
| `z` | thin | 3,692,472 bytes | — | — |
| `z` | fat | 2,950,224 bytes | 1,172,008 KiB | 140 s (warm deps) |

`z` + fat LTO is the shipped profile. The lite build drops winit/x11rb
(nested backend), `material-colors`, `serde_json`, `veyron-ipc` with its
socket thread, the regex-based log filter, the configuration poll timer and
the GLSL decorations, and `MotionConfig::active()` is always false.

## Measurement plan

Use a repeatable nested client workload and record the commit, Rust profile,
kernel, renderer/driver, output size and refresh rate. Measure idle and load RSS,
CPU, startup, frame-time distribution, input-to-action latency, layout cost and
workspace-switch cost. Report raw samples and tool commands; set targets only
after establishing a baseline. Do not include compilation memory in compositor
runtime measurements.
