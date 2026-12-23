# Laptop setup in Vetrune

The Live wizard takes a read-only snapshot at startup. It recognizes Lenovo ThinkPad, ASUS ROG including Zephyrus, Dell XPS 13, 15 and 16, Dell G Series and Ninkear S14 Pro / S14 names in DMI. An unknown laptop can still get recommendations based on its battery, chassis and PCI hardware. The model label does not certify a configuration.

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

## Hardware validation before claiming support

Synthetic Linux sysfs snapshots covered Ninkear S14 Pro and S14, the seven earlier family labels, an unknown machine, hybrid GPUs, AC transitions and discharge while plugged in. Physical validation is outstanding for every family.

- Record the exact model, BIOS, kernel, GPU driver, panel refresh rate and power service. Omit serial numbers.
- Boot the Live image, check the proposed drivers, install on a spare disk and reboot. Check audio output and microphone, camera, touchpad, keyboard lighting, brightness keys, Wi-Fi and Bluetooth after suspend.
- Test lid close and resume, USB-C power, external displays, docking and undocking. On hybrid systems confirm the discrete GPU can sleep when its outputs and clients are idle.
- Compare discharge over equal workloads at fixed brightness and refresh rate. Repeat after switching profiles. Record energy in Wh and elapsed time rather than inferring battery runtime from a frame cap. See [measurement notes](../MEASUREMENTS.md).
