# Vetrune Power Bench

[Инструкция на русском](README.ru.md)

A standalone Rust CLI for measuring whole-laptop battery discharge on Linux and Windows 10/11. It does not install a service, change power settings, generate a workload, inhibit sleep or upload measurements. Run it as a regular user.

## Run a comparison

1. Use the **same physical laptop**. Set the same resolution, refresh rate, measured brightness, radios, peripherals and graphics mode. Equal slider positions may give different brightness. Keep the power source disconnected and the display awake. Let background updates finish. Wait five minutes after sign-in and start near the same temperature and charge, for example 80%.
2. Select the profile manually. Run `./vetrune-power-bench probe` or `.\vetrune-power-bench.exe probe` to check the battery and selected profile.
3. Start the same workload before every run. For example, loop the same local video in the same player with the same hardware decoding settings. Run idle, video and browser scenarios separately. Record dropped frames, task completion and perceived responsiveness alongside each run.
4. Run each command in the appropriate OS. Replace the sample device alias and conditions with yours. Repeat at least three times per OS and profile, changing the filename and alternating the order. Keep each group label constant.

Linux, from a Vetrune terminal

```sh
./vetrune-power-bench run --device laptop1 --scenario video --conditions 150nit-60Hz-wifi --until 20 --out vetrune-1.vpb
```

Windows PowerShell, once per OS

```powershell
.\vetrune-power-bench.exe run --device laptop1 --scenario video --conditions 150nit-60Hz-wifi --until 20 --out win10-1.vpb
.\vetrune-power-bench.exe run --device laptop1 --scenario video --conditions 150nit-60Hz-wifi --until 20 --out win11-1.vpb
```

Transfer the logs to one directory. The first group is the baseline.

```sh
./vetrune-power-bench compare --html results.html win11-1.vpb win10-1.vpb vetrune-1.vpb
```

On Windows substitute `.\vetrune-power-bench.exe`. List all repeats on the same command line. Open the optional standalone HTML report locally. Existing files are never overwritten.

On an Apple Silicon Mac, use `./vetrune-power-bench-macos-arm64 compare` from the portable kit with the same options and files.

## What the numbers mean

- **Runtime** with `--until 20` measures elapsed time up to the first reading at or below 20%. Inspect the actual boundaries. Start at least five percentage points above the target. Supported targets are 10–90%. Wait for completion before reconnecting power. The tool stops recording and leaves the computer running.
- **Fixed time** with `--minutes 60` measures Wh consumed and mean W over a fixed interval. The default is 60 minutes, the range is 10–1440 minutes. Start at or above 15%. Reaching 10% aborts a timed run. A short run cannot establish full runtime.
- **Power** equals the drop in stored Wh divided by elapsed hours. Each group shows medians and min–max ranges. Δ is the percentage change from the first group's median. Lower power and longer measured runtime are favorable for equal work. Small differences within run-to-run variation need more measurements.
- To isolate the effect of Vetrune Power, first repeat the same Linux workload with and without optional tuning. Use `--label tuning-off` and `--label tuning-on`. Compare against both Windows versions separately. Keep equal-quality trials separate from maximum-runtime trials with reduced frame caps. OS differences include drivers and the rest of the system.
- The recorder checks the Vetrune session report and tuning selection or the Windows active plan at the start and end. Windows overlays, Battery Saver, vendor software and short changes between checks may go undetected. Use `--label` to distinguish them. When detection is unavailable a label is required and the group is marked manual. Labels do not switch profiles.
- Samples default to every 30 seconds. `--interval` takes 10–60 seconds and must divide a fixed duration evenly. Use the same interval throughout. Logs contain timestamped JSON Lines, the OS build, profile and user-supplied metadata. Review them before sharing.

## Data quality

The recorder rejects detected AC power, interrupted discharge, rising counters, capacity or pack-count changes, long sample gaps, clock jumps and different endpoint profiles. It requires at least 10 minutes, 0.5 Wh consumed and three counter decreases. Short events between samples can be missed. Identical pack swaps cannot reliably be detected. A partial log cannot be compared. The comparison rejects duplicate start timestamps, different experiment settings, capacity spread above 5%, start charge spread above two percentage points and, for runtime, end charge spread above two points. Device and condition labels are self-reported.

Linux reads [power supply counters](https://docs.kernel.org/power/power_supply_class.html) and requires an adapter online indicator. Charge-only batteries need a design voltage. Their Wh and W are estimates marked with an asterisk. Windows reads [system battery capacity](https://learn.microsoft.com/en-us/windows/win32/power/battery-information-str) in mWh, rejecting relative-only counters. If fuel gauges disagree across operating systems, use an independent meter before making absolute efficiency claims.

## Build from source

Use stable Rust with edition 2024 support. On Windows use the MSVC toolchain and Visual Studio C++ build tools. From this directory run

```sh
cargo build --release --locked
```

The native executable is under `target/release/`. Offline comparison also builds on macOS. Recording requires Linux or Windows.
