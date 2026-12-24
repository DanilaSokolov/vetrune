# Vetrune Power kernel module

`vetrune_power.ko` is an optional event source for experimental Vetrune Power on Linux. It forwards power-supply property changes and post-suspend, post-hibernation and post-restore notifications. It batches notifications for 250 ms from the first event. It does not poll, apply profiles, write to firmware, or set CPU, fan or charging limits.

The module is system-wide. The Vetrune session switch only controls the user-space consumer. The desktop packages do not install or load the module. With the switch off, the shell never starts a kernel event listener. Without the module, the existing UPower signals and periodic samples remain available.

## Try it on Linux

Use a disposable VM or a development machine with a recovery boot option. Install a compiler, make, kmod and the [build files for the exact running kernel](https://docs.kernel.org/kbuild/modules.html). Common packages include `linux-headers` for the stock Arch kernel, `linux-lts-headers` for Arch LTS, `linux-headers-$(uname -r)` on Debian and `kernel-devel-$(uname -r)` on Fedora. The kernel needs module support, the power supply class and sysfs. Sleep events also require power management support. Use a kernel with module unloading enabled for the rollback procedure.

From this directory, build as a normal user. Check the target kernel release before loading.

```sh
make
uname -r
modinfo -F vermagic ./vetrune_power.ko
sudo insmod ./vetrune_power.ko
cat /sys/kernel/vetrune_power/abi_version
```

If the kernel enforces [module signatures](https://docs.kernel.org/admin-guide/module-signing.html), use your distribution's trusted signing process. Leave the module unloaded if you cannot satisfy that policy. Loading an out-of-tree module can mark the kernel as tainted. Never load it into the Docker host to test a container.

Enable **Settings → Power → Experimental Vetrune Power** in a Vetrune build containing this feature. The session checks for the interface on its next sample. A profile selection requests a fresh sample. To inspect it in a terminal, run these commands as the session user.

```sh
desktop --power-json
desktop --power-json --wait-event
```

`kernel_module` contains the readable counters or `null` if unavailable or incompatible. `last_session_report.kernel_events` indicates whether the session had a listener at its last report. The second command waits up to 60 seconds for one notification, then prints a fresh snapshot. Try disconnecting or reconnecting the charger. Timeout, a disabled experiment or a disconnected module returns a nonzero status.

## Optional DKMS installation

Use this instead of a one-off build if you want DKMS to rebuild the driver for kernel updates. Run from this source directory. These commands assume a fresh installation of module version 0.1.0.

```sh
sudo install -d /usr/src/vetrune-power-0.1.0
sudo install -m 0644 Kbuild Makefile dkms.conf vetrune_power.c /usr/src/vetrune-power-0.1.0/
sudo dkms add -m vetrune-power -v 0.1.0
sudo dkms build -m vetrune-power -v 0.1.0 -k "$(uname -r)"
sudo dkms install -m vetrune-power -v 0.1.0 -k "$(uname -r)"
sudo modprobe vetrune_power
```

DKMS rebuilds do not enable the session experiment. This project does not add a boot-time modules-load rule.

## Rollback

Turn off the switch or run `desktop --power-experimental off`. This stops the helper for your session. To unload the module for the entire machine, use `sudo rmmod vetrune_power`. For a DKMS installation, remove the registered builds with `sudo dkms remove -m vetrune-power -v 0.1.0 --all`.

## Read-only sysfs ABI

All fields under `/sys/kernel/vetrune_power/` are decimal integers terminated by a newline. Counters restart when the module loads.

| File | Meaning |
| --- | --- |
| `abi_version` | Interface version, currently 1. Other versions are ignored. |
| `event_seq` | Published batches. Read once, wait for `POLLPRI`, then read from offset zero. |
| `resume_count` | Post-transition callbacks, including aborted suspend attempts and PM test cycles. |

A batch can include peripheral batteries and several hardware events. The Rust listener wakes the normal sampler through a bounded channel. The sampler reads the current state before making any decision. On unload, pending work is cancelled and listeners receive a final wakeup with a failed read. The session can attach again on a later sample.

## Verification scope

Built with Kbuild for Debian 6.12.122 on x86_64 and arm64 and with DKMS on x86_64. QEMU guests on both architectures loaded, unloaded and reloaded the module with Linux's `test_power` supplier. The arm64 guest also ran the Rust event diagnostic, a PM freezer test and removal with a blocked listener. The x86_64 guest unloaded with pending work. Physical sleep, charger behavior, power consumption, Secure Boot and other distributions still need hardware validation.
