# Laptop setup in Vetrune

The Live wizard takes a read-only snapshot at startup. It recognizes Lenovo ThinkPad, ASUS ROG including Zephyrus, Dell XPS 13, 15 and 16, Dell G Series, Ninkear S14 Pro / S14 and SDEVICES SDNB-M16iA names in DMI. An unknown laptop can still get recommendations based on its battery, chassis and PCI hardware. The model label does not certify a configuration.

## SDEVICES SDNB-M16iA

The installer recognizes `SDNB-M16iA` and the versioned form `SDNB-M16iA_V0.59.51` in DMI product fields. A [public system report](https://browser.geekbench.com/v6/compute/1835979) lists the base model as SDEVICES LLC SDNB-M16iA. A matching board or BIOS string can help with missing product data. The version suffix alone cannot identify the machine.

Check `desktop --hardware-json` for detected PCI devices and `desktop --power-json` for `laptop_family`, battery readings and the available CPU policy. The model label never forces a CPU, graphics driver, firmware setting or charge limit. Recognition was checked with synthetic DMI data. Physical validation is pending.

## Ninkear S14 Pro and S14

Ninkear also lists a [14-inch S14 with a Ryzen 5 6600H and a 2240×1400 panel](https://store.ninkear.com/products/ninkear-s14-laptop). The installer uses the model reported by the firmware. It does not infer a Pro variant from the CPU or screen. If the firmware uses a generic model name, check the PCI devices in `desktop --hardware-json`.

- On the Radeon 660M configuration, check for `amdgpu` on the GPU and `vulkan-radeon` in the Arch driver selection. Debian and Fedora use Mesa Vulkan with AMD graphics firmware. Wireless and audio packages depend on the controllers found on your unit.
- In **Settings → Displays → Resolution**, choose **Automatic** to follow the panel’s preferred mode. A 2240×1400 panel that advertises this mode uses 125% scaling, giving 1792×1120 logical points. Manual modes remain available when supported. Confirm the change within 15 seconds to save it. The model name never forces a particular resolution.
- Check brightness controls, suspend and resume, camera privacy shutter and battery status on the actual laptop. The installer does not control the physical shutter.

## Review before installing

1. Choose a kernel and open **Hardware and drivers**. Check each GPU, audio controller and PCI network adapter against its driver in the Live session. A missing binding here can signal a missing module or firmware. The installed kernel can bind a different driver.
2. Review optional packages. The wizard checks its local repository catalog before adding laptop suggestions. Use the checkboxes to correct the selection. The software page uses the same selection, so removing a package there also clears its checkbox. Review the final list, especially if you need an offline Debian installation.
3. On a machine with a system battery, choose whether to enable **Auto Boost**. Disable it to keep the standard Automatic policy. The Arch and Debian Live installers save the choice for the new user. The Fedora Live hook can seed `/etc/vetrune-power-profile`. An existing user preference always takes priority.

| Component | Selection rules |
| --- | --- |
| CPU | Arch installs Intel or AMD microcode based on the processor. Debian and Fedora check their package catalogs for the appropriate microcode. |
| Graphics | Keep Vulkan drivers for both GPUs on hybrid machines. Intel and AMD video acceleration packages are candidates when available. Application codec support and GPU generation determine whether hardware decoding works. |
| NVIDIA on Arch | The installer reads chipset names from hwdata. With recognized TU, GA, AD or GB chips on **all** NVIDIA GPUs, it checks for `nvidia-utils` and the module matching `linux` or `linux-lts`. The user-space libraries are proprietary. Nouveau remains selectable. Unknown or mixed generations and other kernels default to Nouveau. No automatic DKMS or AUR builds. See the [Arch driver transition](https://archlinux.org/news/nvidia-590-driver-drops-pascal-support-main-packages-switch-to-open-kernel-modules/). |
| Wireless and audio | Arch includes `linux-firmware`. Debian and Fedora check for firmware for Intel, Qualcomm, MediaTek, Realtek and Broadcom PCI devices. Audio suggestions include ALSA UCM and Sound Open Firmware where applicable. USB-only adapters may need manual selection. |
| Power | The wizard reports detected vendor modules and [platform profile choices](https://docs.kernel.org/userspace-api/sysfs-platform_profile.html). The session uses the Power Profiles D-Bus API. The wizard does not change BIOS settings, thermal limits, fan curves, MUX settings or battery charging thresholds. |

## Inspect the installed session

```sh
desktop --hardware-json
desktop --power-profile auto-boost
desktop --power-json
```

Hardware JSON lists candidates **before** repository checks and manual corrections. It excludes serial numbers and network credentials. The power command reports the requested profile and frame cap. Confirm the system service's response in Settings. Use `desktop --power-profile automatic` to restore Balanced on AC.

Auto Boost caps rendering at 180 FPS on confirmed external power, 60 FPS on battery or while discharging even with a charger attached, and 90 FPS when the source is unknown. These are ceilings. Actual presentation depends on the display and compositor. If the daemon rejects Performance as unsupported, Vetrune requests Balanced. It leaves competing power managers in control.

## Experimental Vetrune Power

In a Vetrune Linux session, open **Settings → Power → Experimental Vetrune Power**. The switch defaults to off for new and existing users. Enabling it keeps the selected profile and adds **Adaptive** to Settings and the battery menu. The preference survives sign-out. Disabling the experiment stops the helper and returns Adaptive to Automatic. The other five profiles keep their selection.

The shell starts `vetrune-powerd` from its own executable with a private socket. The helper runs as the session user and exits when the shell disconnects. It needs no system service or separate package. The shell still schedules samples and receives UPower events. Only one backend at a time records battery history, asks the compositor for a frame cap and contacts the Linux Power Profiles service. On a failed request the shell reverts to its built-in sampler. Toggle the experiment off and back on to retry.

**Adaptive** starts at Balanced (90 FPS cap). During discharge it requests Power Saver (60 FPS cap), including when a connected adapter cannot keep up. Only on confirmed external power without discharge does it sample aggregate CPU load every five seconds. Two consecutive intervals at or above 70% request Performance (180 FPS cap). Two at or below 35% return to Balanced. Unsupported Performance requests fall back to Balanced in the system service. The compositor cap is independent. These thresholds are experimental and battery-life improvements have not been verified on hardware.

The optional [Vetrune Power kernel module](../linux/vetrune_power/README.md) provides power-supply and resume notifications. Its installation and removal are separate from the session toggle. The shell subscribes only when the experiment is enabled and the module exposes ABI 1. Without it, UPower and periodic sampling continue to work.

### Manual hardware controls

Open **Settings → Power** and enable **Experimental Vetrune Power**. Scroll to the hardware card. Vetrune scans Linux interfaces when the card opens. **Refresh** rescans devices and discards pending edits. The reported capabilities depend on the active drivers, even on machines with identical model names. The card shows a snapshot and does not continuously poll sensors.

| Control | What the operation changes |
| --- | --- |
| [CPU frequency](https://docs.kernel.org/admin-guide/pm/cpufreq.html) | Select a policy such as `policy0`. The minimum and maximum apply to all CPUs sharing it. Sliders use MHz and snap to the driver's frequency list when present. The JSON uses kHz. The hardware can still throttle. |
| [Battery](https://github.com/torvalds/linux/blob/master/Documentation/ABI/testing/sysfs-class-power) | Choose a system battery. Only exposed `charge_control_start_threshold` and `charge_control_end_threshold` values are shown. A single writable stop threshold works independently. The start must be below the stop. Some drivers only accept specific steps. |
| [Firmware profile](https://docs.kernel.org/userspace-api/sysfs-platform_profile.html) | Select an advertised standard profile. It can affect both cooling and performance. A power service may subsequently change the profile. |
| [Fans](https://docs.kernel.org/admin-guide/laptops/thinkpad-acpi.html) | Generic hwmon fans report RPM only. For ThinkPad channel 1, boost requires an already enabled `thinkpad_acpi` fan control interface, automatic mode, the documented procfs level commands and an idle driver watchdog. The helper arms a 45-second watchdog, requests normal level 7 for 30 seconds, then requests and checks automatic mode before clearing the timer. The driver watchdog is a safety fallback and does not guarantee automatic mode. Use **Automatic control** if the fan remains in manual mode. |

The card disables writes if the session reports TLP or auto-cpufreq as the active manager. The desktop packages install `/usr/lib/vetrune/vetrune-power-helper` and the Polkit action `org.vetrune.power.manage`. A checkout without an installed helper or `pkexec` supports inspection only. The optional kernel module is independent of these controls.

Record the original values. Each **Apply** authorizes one operation and reloads the card. The privileged helper uses only fixed Linux interfaces and rechecks the selection and bounds. It verifies both ends of an interval and attempts rollback if the driver rejects or rounds a value. If restoration cannot be confirmed, inspect the actual values before continuing. To revert a manual change, reapply the recorded values. Firmware may retain charging thresholds after shutdown. Neither disabling the experiment nor logging out restores earlier limits. Vetrune does not reapply manual limits at startup.

Use `desktop --power-json` to inspect `capabilities.cpus`, `batteries`, `fans` and `platform_profile_available`. The `--sysfs DIRECTORY` option is for read-only diagnostics. Synthetic checks cover interval ordering, stale selections, read-only endpoints, unsupported fans and rollback. Driver behavior and Polkit prompts still require physical testing.

For the same controls from a Vetrune terminal, run the following commands in order. The last command disables the experiment.

```sh
desktop --power-experimental on
desktop --power-profile adaptive
desktop --power-json
desktop --power-experimental off
```

In the JSON output, `experimental` is the saved preference and `profile` is the supply-based plan. Check `last_session_report` for the last reported backend, load-dependent target, compositor acknowledgement and system profile. This field is null when the preference has no matching session report or when inspecting a synthetic sysfs tree.

## Hardware validation before claiming support

Synthetic Linux sysfs snapshots covered SDEVICES SDNB-M16iA, Ninkear S14 Pro and S14, the seven earlier family labels, an unknown machine, hybrid GPUs, AC transitions and discharge while plugged in. Physical validation is outstanding for every family.

- Record the exact model, BIOS, kernel, GPU driver, panel refresh rate and power service. Omit serial numbers.
- Boot the Live image, check the proposed drivers, install on a spare disk and reboot. Check audio output and microphone, camera, touchpad, keyboard lighting, brightness keys, Wi-Fi and Bluetooth after suspend.
- Test lid close and resume, USB-C power, external displays, docking and undocking. On hybrid systems confirm the discrete GPU can sleep when its outputs and clients are idle.
- Compare discharge over equal workloads at fixed brightness and refresh rate. Repeat after switching profiles. Record energy in Wh and elapsed time rather than inferring battery runtime from a frame cap. See [measurement notes](../MEASUREMENTS.md).
