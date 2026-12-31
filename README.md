# Vetrune Desktop

**A Rust and Wayland desktop for Linux. Show your slides to the whole class while keeping your notes in a separate window.**

[Download v0.11.3](https://github.com/DanilaSokolov/vetrune/releases/tag/v0.11.3) · [Install on Linux](#install-on-linux) · [Try in Docker](#try-vetrune) · [Русский](README.ru.md)

[![A Vetrune Teleport viewer following tab changes in UI Gallery](docs/screenshots/teleport.png)](docs/window-handoff.md)

*Four snapshots from the viewer as the presenter switches tabs in UI Gallery. The animation plays at a reduced pace.*

## Try Vetrune Teleport

**v0.11.3** offers two experimental ways to share one Wayland window. Open **Window → Vetrune Teleport** or search for Teleport in Applications. Devices must be able to reach each other on the same trusted IPv4 network over Wi-Fi or Ethernet.

| Audience | What viewers need | How to join |
| --- | --- | --- |
| [One other computer](docs/window-handoff.md) | Vetrune with Teleport | Compare six digits on both screens |
| [A class of up to 30](docs/teleport-classroom.md) | Chrome or Chromium for the invitation, or a browser with school trust for HTTPS | Open the invitation or managed link and enter eight digits |

### Share with another computer

1. Launch **Vetrune UI Gallery**. In Teleport, click **Share a window** and select Gallery.
2. On the second computer, choose **Receive** and select the presenter within two minutes. Confirm on both devices only if the codes match.
3. Switch tabs in Gallery and cover it with Notes. The viewer should still see Gallery. Close Gallery to end the session.

### Present to a class

**New in v0.11.0** · Start a lesson without installing a certificate. Send the HTML invitation through a trusted channel and give students the eight-digit code separately. Schools with a [managed certificate](docs/teleport-classroom.md#set-up-the-presenting-computer) can still use the HTTPS link.

1. Choose **Classroom**, select the window and review the preview. Click **Start class** to open the local server.
2. Click **Save invitation** and send the HTML file from `~/Downloads` through a trusted channel. Students open it locally in Chrome or Chromium. Give them the eight-digit code separately. The same code works with the managed link. Admission closes after five minutes or once 30 seats are taken.
3. **Close admission** keeps current viewers connected. **Pause** clears the picture and keeps connections open. **Stop sharing** disconnects everyone and closes the server.

[![Presenter controls with 30 connected viewers and admission closed](docs/screenshots/teleport-classroom.png)](docs/screenshots/teleport-classroom.png)

*On an isolated network, 30 Chromium tabs joined using an invitation. A 31st was refused. [Tell us how it works on classroom Wi-Fi](https://github.com/DanilaSokolov/vetrune/issues/new) with the browsers and device count you tried. Keep invitations and codes private.*

**When does Teleport run?** It starts on demand. Classroom captures frames from the first viewer’s arrival until the last viewer leaves, except during pauses. Minimizing Teleport keeps sharing active. Closing Teleport exits the process.

**Can’t connect?** Check whether the Wi-Fi network isolates devices. Paired sharing uses UDP 39741 and TCP 39742. Classroom uses UDP 39743 for the invitation or TCP 39743 for managed HTTPS. Allow only trusted local peers. Never forward these ports to the internet.

**What can viewers see?** The app runs on the presenter’s computer. Both modes send the selected window over TLS 1.3 without remote input, audio or clipboard access. Viewers can see and record anything drawn inside that window, including in-app messages. The shared classroom code grants access without identifying individual students.

## The desktop

[![Vetrune on Debian with Files, Terminal and the Dock](docs/screenshots/desktop.png)](docs/screenshots/desktop.png)

**Vetrune is an experimental Linux desktop environment written in Rust.** Its Wayland compositor uses Smithay for window management and input. The desktop includes a Dock, file manager, terminal, text editor and system monitor.

[**Download stable**](https://github.com/DanilaSokolov/vetrune/releases/latest) · [Nightly](https://github.com/DanilaSokolov/vetrune/releases/tag/nightly) · [Arch Linux demo · 40s](https://www.youtube.com/watch?v=odNQ6QhX7G4) · [Desktop video · 38s](docs/media/vetrune-demo.mp4) · [Try in Docker](#try-vetrune) · [Screenshots](#screenshots) · [Install on Linux](#install-on-linux) · [Build from source](#build-from-source) · [Contribute](CONTRIBUTING.md) · [Русский](README.ru.md)

Preview a full Wayland session in your browser with Docker, or install Vetrune alongside your current desktop on **Debian 13, Fedora 44 or Arch Linux**. Direct sessions use DRM/KMS and Vulkan. The [native preview](#in-a-native-gpu-window) uses wgpu with Vulkan on Linux or Metal on macOS.

**Vetrune Power** · [Maximum battery life](docs/laptops.md#experimental-vetrune-power) limits compositing to 30 FPS and simplifies window effects. Review the [optional hardware controls](docs/laptops.md#battery-session) before enabling them on your laptop.

**Have ten minutes on a Linux laptop?** Try two-finger scrolling after suspend, move an X11 window to an external display, or unplug a charger on a 120–180 Hz panel. [Report one result](https://github.com/DanilaSokolov/vetrune/issues/new?template=hardware-report.yml), including what worked. See [how to test without replacing your desktop](CONTRIBUTING.md#test-on-linux-hardware).

## Linux builds

| Distribution | GitHub Actions | x86_64 artifacts | Build instructions |
| --- | --- | --- | --- |
| Debian 13 | [![Debian 13 build](https://github.com/DanilaSokolov/vetrune/actions/workflows/debian.yml/badge.svg)](https://github.com/DanilaSokolov/vetrune/actions/workflows/debian.yml) | `.deb` and `.run` | [Guide](linux/packages/README.md) |
| Fedora 44 | [![Fedora 44 build](https://github.com/DanilaSokolov/vetrune/actions/workflows/fedora.yml/badge.svg)](https://github.com/DanilaSokolov/vetrune/actions/workflows/fedora.yml) | `.rpm` and `.run` | [Guide](linux/packages/README.md) |
| Arch Linux | [![Arch Linux build](https://github.com/DanilaSokolov/vetrune/actions/workflows/arch.yml/badge.svg)](https://github.com/DanilaSokolov/vetrune/actions/workflows/arch.yml) | `.pkg.tar.zst` | [Guide](arch/README.md) |

[All releases](https://github.com/DanilaSokolov/vetrune/releases) · [Arch Linux installer walkthrough](#arch-linux-installation-walkthrough) · [Release workflow](https://github.com/DanilaSokolov/vetrune/actions/workflows/release.yml) · [MIT license](LICENSE)

Each release includes three native packages, the Debian and Fedora graphical installers, and a single `SHA256SUMS` file. Download the file for your distribution and `SHA256SUMS` into an empty directory, then run `sha256sum --check --ignore-missing SHA256SUMS` there. Each downloaded file should report `OK`. The per-distribution workflows also retain build artifacts for 14 days.

## Try Vetrune

### In a browser

With Git and Docker Compose v2 installed, run the following commands. This starts a local preview without replacing your desktop session.

```sh
git clone https://github.com/DanilaSokolov/vetrune.git
cd vetrune
VETRUNE_LANGUAGE=en docker compose -f compose.wayland.yaml up -d --build
```

Open [the local desktop](http://127.0.0.1:6081/vnc.html?autoconnect=1&resize=scale) after the image finishes building. The Debian container runs its own Wayland session. The browser connects through noVNC without a password. Keep this port on loopback.

To stop the preview, run `docker compose -f compose.wayland.yaml down`. The named volume keeps the demo user's home directory. Packages installed inside the container disappear when it is recreated.

### Window scaling and Notes

On a native Linux desktop, open **Settings → Displays**, select a monitor in the diagram and choose **Automatic**, a preset or a custom percentage from 75% to 300%. Both `137.5` and `137,5%` work. Repeat for each extended display, click **Apply** and keep the changes within 15 seconds. Vetrune saves the layout and scale for that set of connectors. Mirroring uses the primary display’s scale and preserves the other display’s independent setting. Changing scale alone leaves resolution and refresh rate unchanged.

**Switch displays during a game.** Press **Super+P** to open Displays. In a native DRM session, confirm your layout, then select **Save as… → Work** or **Gaming**. Each shortcut stores the primary screen, positions, mirroring, resolution, refresh rate, scale and VRR choices for the connected ports. Open the brightness menu to switch profiles or change one display’s refresh rate. Keep the change within 15 seconds or the compositor restores the previous layout. A power profile can limit the active rate. The X11 scaling preference stays separate. If you already customized shortcuts, assign **Displays** in Keyboard settings.

**Mixed refresh rates.** In an extended desktop with mirroring off, Vetrune schedules each monitor at its own refresh rate within the power limit. With direct Vulkan presentation, each output gets a separate render thread and queue when rates differ. Each queue can import eligible linear DMA-BUFs on the same GPU. Windows spanning outputs use a shared pixel copy. KMS also supports per-output fullscreen scanout, with experimental DMA-BUF export and overlay planes available separately. [Hardware checks and limitations](GPU.md#разные-частоты-обновления).

When a window crosses displays, the one containing the largest part of the window determines its preferred scale. Vetrune advertises `wp_fractional_scale_v1` and `wp_viewporter` so Wayland clients can redraw at the new density. The compositor rounds to the nearest 1/120. Integer-only clients may appear softer. See [rendering and hardware checks](GPU.md#масштаб-мониторов).

In **Settings → Displays → X11 applications · all displays**, choose how integrated XWayland scales applications. The setting is saved immediately and applies to all X11 windows. Some applications need to be reopened.

- **Whole interface** (default) scales icons and controls along with text in applications that support integer HiDPI. At 150%, they render at 2× (192 DPI) and Vetrune reduces the image to fit. This uses more graphics memory and can soften text.
- **Sharp text** uses 144 DPI at 150% on one screen. Some icons and controls may stay small.

XWayland shares one pixel grid across displays, based on the highest independent scale with a minimum of 100%. Lower-scale displays may look softer. For compatibility, set `VETRUNE_XWAYLAND_SCALE=legacy` before starting the session to force 100% rendering.

The Docker preview uses one virtual display. Enter a percentage and press Enter or **Apply**. **Automatic** selects 100%, 125%, 200% or 250% according to resolution. The Mac and Linux preview launchers use the host display size when available. A container without host display information falls back to 1920×1080.

In **Notes**, click **+** or press **Ctrl+N** to start a note. **Aa** previews installed fonts with Cyrillic and Latin glyphs and sets the size for all notes. The choice is saved separately from note content.

### Laptop setup

[Vetrune Power Bench](tools/power-bench/README.md) measures battery discharge on the same laptop under Vetrune, Windows 10 and Windows 11. Record fixed-duration workloads or time a charge window such as 80% to 20%. Compare repeated runs in a local HTML report.

[Download Power Bench 0.1.0](https://github.com/DanilaSokolov/vetrune/releases/download/v0.11.3/Vetrune-Power-Bench-0.1.0.zip) separately from the desktop packages. The ZIP includes Linux x86_64 and Windows x64 recorders and an Apple Silicon build for offline comparisons.

The Live installer identifies ThinkPad, ASUS ROG and Zephyrus, Dell XPS 13, 15 and 16, Dell G Series, Ninkear S14 Pro / S14 and SDEVICES SDNB-M16iA machines. It proposes packages based on detected devices and the distribution catalog. Review them on the driver page. Auto Boost requests Performance on external power and Power Saver when discharging. Existing profile choices are preserved.

Run `desktop --hardware-json` for the detected hardware and candidate packages, or `desktop --power-json` to inspect the current power plan. See [laptop setup and hardware validation](docs/laptops.md) for limits and the release checklist.

**Maximum battery life** (`desktop --power-profile endurance`) caps compositing at 30 FPS and skips window shadows. Automatic modes use the same limit at 15% battery while draining. See **System Monitor → Energy** or `measured_discharge` in the JSON output for estimated average watts over 5–60 minutes of continuous discharge. See [measurement limits](MEASUREMENTS.md).

**Experimental Vetrune Power** is off by default. Enable it in **Settings → Power** to start the Vetrune-only session helper, inspect CPU and firmware capabilities and choose **Adaptive**. The switch takes effect without signing out. [Power profiles and rollback](docs/laptops.md#experimental-vetrune-power) describes the policy and its limits. The optional [Linux kernel module](linux/vetrune_power/README.md) wakes the sampler on power supply and resume events.

**[Optional power tuning](docs/laptops.md#battery-session)** applies selected controls during battery discharge in Power Saver. Choose PCIe, USB cameras, Wi-Fi, NVMe, idle secondary graphics, CPU energy preference, boost limits or deep sleep. Each option requires driver support. Authorize one session in Settings and stop it to restore previous values.

The [hardware controls](docs/laptops.md#manual-hardware-controls) panel detects CPU frequency policies, battery charging thresholds, firmware profiles and fan speeds. Supported ThinkPads also offer a 30-second cooling boost. Manual changes require administrator approval through Polkit. Record the original values before changing them. Turning off the experiment does not undo hardware changes.

### X11 applications

Since 0.7.0, Vetrune manages X11 windows directly in the Smithay compositor. Install Xwayland (`xorg-xwayland` on Arch, `xorg-x11-server-Xwayland` on Fedora or `xwayland` on Debian). Vetrune tries [xwayland-satellite](https://github.com/Supreeeme/xwayland-satellite) if the built-in manager fails. To select the fallback at login, set `VETRUNE_XWAYLAND=satellite`. Older releases through 0.6 require satellite for X11.

The compositor reserves a separate local X display, disables TCP and sets a per-session Xauthority file. Launch apps from the Vetrune session so they inherit the correct display. Set `VETRUNE_XWAYLAND=0` before starting the session to opt out. If neither backend starts, the Wayland session stays available. If satellite exits, Vetrune restarts it with bounded backoff and reuses the display and authorization file. Reopen affected X11 applications. Existing X11 connections cannot be restored.

Vetrune keeps up to 1 MiB of plain UTF-8 clipboard text from the focused X11 bridge in memory after the source closes. A new copy, explicit clear or session lock replaces or clears it. PRIMARY remains separate. Rich content and offers with unknown formats or privacy markers are left with the source. An X11 application that exports a password as ordinary text cannot be distinguished from a normal copy.

Choose **Window → Toggle full screen** or press `Super+F11` to switch the active window between fullscreen and its previous size. Existing keyboard profiles keep their bindings. Assign **Toggle full screen** in **Settings → Keyboard** to enable the menu item if the shortcut is missing. Some X11 games send their initial request before the bridge has assigned a window role. Use the shortcut if such a game opens cropped.

Run `vetrune-compositor --xwayland-info` from Vetrune Terminal to inspect the X11 client's OpenGL renderer. The satellite Docker preview ran glxgears and Neverball with Mesa llvmpipe. We verified menu input and the 800×600 → 1440×900 → 800×600 transition. Hardware acceleration, Steam and Proton still need validation on physical GPUs. See [XWayland diagnostics](GPU.md#xwayland).

### Vetrune UI Gallery

Open **Applications → Development → Vetrune UI Gallery**, or run `cargo run --locked -- --ui-gallery` from the checkout. Explore controls, dialogs and animations. Search 108 vector icons by key or by English or Russian name, adjust the preview size and copy a key for use in Vetrune UI. Changes to the preview palette, style and zoom stay inside the gallery.

[![Vetrune UI Gallery overview](docs/screenshots/ui-gallery.png)](docs/platform.md)

To start a separate Docker session with the gallery already open, run

```sh
VETRUNE_GALLERY=1 VETRUNE_PORT=6088 VETRUNE_LANGUAGE=en docker compose -p vetrune-gallery -f compose.wayland.yaml up -d --build
```

Open [the local gallery](http://127.0.0.1:6088/vnc.html?autoconnect=1&resize=scale). To stop that session, run `docker compose -p vetrune-gallery -f compose.wayland.yaml down`.

### In a native GPU window

With Docker, a current stable Rust toolchain and the host build tools installed, run the following from Linux or macOS.

```sh
VETRUNE_LANGUAGE=en ./gpu.sh
```

The Linux desktop runs in Docker. A native viewer on the host composites its layers using wgpu with Vulkan on Linux or Metal on macOS. Run `./gpu.sh --adapters` to list available GPUs and `./gpu.sh --attach` to reconnect to a running preview.

On macOS the launcher reads local system fonts and folder icons. It caches fonts in the ignored `local-fonts/` directory and sends native folder sizes from 16 to 1024 pixels to the container's temporary memory at startup. The icons stay out of the image and release packages. For a personal Linux installation, run `./tools/export-folder-icons.sh "$HOME/Downloads/vetrune-folders"` on your Mac and copy the PNGs into `~/.local/share/vetrune/folders/` on Linux before starting the session. Vetrune uses its built-in folder artwork when no pack is present.

### On Linux without Docker

Install the build and runtime dependencies listed in the [graphics guide](GPU.md). Run `./linux-native.sh` inside an existing graphical session for a windowed preview. For a direct session, log in on a free virtual console as a regular user and run `./linux-native.sh --drm`. This mode needs a supported Vulkan driver, a KMS device and access to the active seat.

**Hardware support is experimental.** Direct scanout, hardware cursors, display hotplug and power controls depend on the GPU, drivers and services available on the machine. Keep a working desktop session available while evaluating Vetrune.

## Screenshots

[Download the desktop tour](https://github.com/DanilaSokolov/vetrune/raw/refs/heads/main/docs/media/vetrune-demo.mp4) (MP4, 1080p, 38 seconds) · [Social preview](docs/media/vetrune-social.png)

| Files | Terminal |
| --- | --- |
| [![Files with sidebar and icon view](docs/screenshots/files.png)](docs/screenshots/files.png) | [![Terminal appearance settings](docs/screenshots/terminal.png)](docs/screenshots/terminal.png) |
| **System Monitor** | **System Settings** |
| [![System Monitor with live CPU and memory charts](docs/screenshots/monitor.png)](docs/screenshots/monitor.png) | [![System Settings with appearance options](docs/screenshots/settings.png)](docs/screenshots/settings.png) |

The screenshots show the English interface in the Docker preview. Click any image to see it at full resolution.

### Desktop wallpapers

Choose a collection and click a thumbnail in **System Settings → Appearance**. Open **System Settings → Wallpapers** for larger previews of all 35 images in seven collections. The desktop remembers your selection between sessions. The Vetrune tab keeps the original gradients and any wallpaper bundled with your active theme.

[![All 35 Vetrune wallpapers](docs/screenshots/wallpapers.jpg)](share/vetrune/wallpapers/)

The four generated backgrounds render at the display resolution. The 35 bundled photos are 1672 × 941. For higher resolution originals, place matching filenames under `~/.local/share/vetrune/wallpapers/<width>x<height>/` (or use `$XDG_DATA_HOME`). For example, use `5120x2880/space-1.jpg`. The loader checks 1920×1080, 2560×1440, 3200×1800, 3840×2160 and 5120×2880. It prefers the smallest image that fills the display, then the largest available fallback. [Remaining artwork](#todo).

### Vetrune Places

In **Files**, choose **Network folder** in the sidebar or press **Ctrl+K**. Select SMB, SFTP, WebDAV over HTTPS or NFS. Enter a server such as `files.example.org` and a folder such as `/class` in separate fields. Open **Advanced** for a nonstandard port or SMB domain. Pin a folder to reconnect from the sidebar. Bookmarks never store passwords.

Use the eject button to disconnect. Dragging between local and network folders copies the item and keeps the original. See [Linux packages, authentication and verification](docs/platform.md#vetrune-places).

### Vetrune Share and connection profiles

These features are in the development tree. Use the **monitor icon** in the top bar to [present a window or display to a class](docs/teleport-classroom.md). Display sharing starts paused. Send the invitation and code separately, close private documents, then resume. The **Projector** tab temporarily mirrors the primary display to a second output in a native DRM session. Stop from the top bar to restore the previous layout.

* **Wi-Fi → Work connection** groups a saved NetworkManager connection, VPN, proxy for new apps, default printer and shortcuts to network folders into Home, School and Office modes. Open a shortcut in Files to confirm the connection.
* **Terminal → Connections** opens SSH, Docker or Podman in a separate window. Check a new SSH host fingerprint with its owner. The SFTP shortcut opens Files for confirmation.
* **Settings → Profile** previews, saves and restores selected appearance, keyboard and terminal settings in a trusted local Git repository. Use a private repository because terminal profiles include host and user names. Network fetches and pushes remain manual.
* With Bubblewrap installed, right-click a supported built-in app in Applications and choose **Open offline (isolated)**. This instance has a temporary home, no network and no session bus. Its temporary files are discarded when it exits.

### Vetrune Nearby

Send a local file directly between two Linux computers running Vetrune. In **Files → Nearby devices** on the receiving computer, turn on **Receive files for 10 minutes**. On the other computer, drag a file onto **Nearby devices** or right-click it and choose **Send to nearby device…**. Choose the recipient, compare the six digits on both screens and confirm on each device.

The file appears in **Downloads**. Existing files keep their names and the new copy gets a suffix. Receiving is off by default. [Network requirements, privacy and limits](docs/platform.md#vetrune-nearby).

### Vetrune Print

Open **Vetrune Print** from Applications, or select a PDF, PNG, JPEG or TXT file in **Files** and press **Ctrl+P**. In **Text Editor**, the same shortcut opens a preview of your current text, including unsaved changes. Review the printer, paper, copies, pages, color and two-sided printing before you send the job.

**Printers** lists CUPS queues and lets you add an IPP Everywhere printer. **Print queue** lets you pause, resume or cancel jobs. In **Scan to PDF**, scan each sheet, move or remove pages and save the document under a new name. You can open the saved PDF for printing immediately.

See [Linux packages, device setup and limitations](docs/platform.md#vetrune-print).

### Audio and connections

In **Settings → Sound**, choose the output and microphone, adjust their levels or route individual applications. **Advanced** includes recording sources, ports and device profiles. **Bluetooth** groups connected, saved and new devices. Search by name when eight or more devices are listed. Open **Details** to check the address, change trust or forget a device.

**Settings → Network** shows NetworkManager’s internet status, active wired and wireless connections and the last available Wi-Fi signal level. **Check connection** requests a fresh connectivity check from NetworkManager. Open **Advanced** in a connection profile to edit IPv4, IPv6, DNS and routes.

In **VPN**, choose a trusted `.conf` or `.ovpn` file. If Vetrune cannot identify the format, select it under **Advanced**. You can also paste a configuration there. NetworkManager may connect immediately after import. **Proxy** applies to newly launched applications that read proxy environment variables.

The panel menus link to the corresponding pages. See [device controls and runtime packages](docs/platform.md#device-controls) for setup and limitations. The Docker preview uses the container's own services.

### Removable storage

Connect a USB flash drive or external USB SSD while signed in. Open **Files → Removable drives** to browse a volume or mount it manually. Use the eject button or right-click a volume and choose **Safely Remove**. Finish copying and wait for confirmation before unplugging the drive.

**Settings → General → Removable drives** controls automatic mounting for newly attached volumes. See [session requirements and limitations](docs/platform.md#removable-storage).

### Update Center

Use **App Store → Update Center** to check available upgrades on Arch Linux, Debian and Fedora. Debian users can refresh APT indexes separately. Fedora uses DNF5 for package search, installation and updates, and RPM to check installed versions. See [platform details and firmware updates](docs/release-0.8.md#update-center).

#### Arch Linux updates

The [login session](docs/platform.md#login-and-activation) integrates with systemd and the user D-Bus. Settings publishes application appearance through the desktop portal. See [GPU monitoring](docs/platform.md#graphics-telemetry) for per-adapter counters and the macOS preview.

Pacman hooks invalidate cached updates and prompt for a new login after Vetrune upgrades. Install [arch-audit](https://man.archlinux.org/man/arch-audit.1.en) to include security advisories. The Store uses Reflector when available. If it is missing or cannot return a list, Vetrune measures downloads of `core.db` from up to five configured HTTPS mirrors. Neither check edits the system mirror list. Cache cleanup with paccache requires confirmation. [Local binary packaging and signed repository instructions](arch/REPOSITORY.md) include the opt-in `arch/repo/publish-signed.sh` helper, which uses an existing maintainer key and never generates or uploads keys.

For a disposable Arch Docker preview with an existing `demo` account, copy [the setup script](docker/arch-store.sh) and [its sudoers rule](docker/vetrune-store-arch.sudoers) into the same root-owned directory inside the container. Run `sh arch-store.sh` as root there and set the account password with `passwd demo`. When running emulated x86_64 with an incompatible pacman syscall filter, set `VETRUNE_EMULATED_X86=1` for that setup command to use the external HTTPS downloader. Package signature checks remain enabled. This setup permits one official package per install or a full interactive upgrade. The password is local to the container.

For package installations via sudo, the password prompt defaults to **Never**. Choose **15 minutes** to keep it in this Store window after a successful installation. Further installations require confirmation and do not extend the timer. **Always** requires an unlocked Secret Service collection on Linux and saves your Linux password there. Other applications with access to that collection may be able to read it. Use **Forget password** in the sidebar to remove it. The preview disables permanent storage. Polkit and full system upgrades handle authorization separately.

In an installed Arch session, open **App Store → Update Center**. The Store shows the running kernel, detected GPU drivers, and installed and available package versions. The update filter matches package names and descriptions from the private pacman database. Kernel packages appear first, followed by drivers, firmware and other packages. Classification uses package names and installed kernel metadata. Unrecognized drivers still appear under general packages.

Vetrune runs [checkupdates](https://man.archlinux.org/man/checkupdates.8.en) with a separate per-user sync database. This requires `pacman-contrib` and `fakeroot`. By default the shell checks after 45 seconds if there are no recent results, then every six hours, retrying failures after 30 minutes. Click a notification to review changes. Disable scheduled checks and alerts on the same page. Manual checks remain available. AUR packages are excluded. Live sessions skip this feature. The Arch Docker setup script enables it with `/etc/vetrune-arch-updates`. Reopen the Store after updating an existing preview.

Read [Arch news](https://archlinux.org/news/) before updating. **Update system** opens `sudo -k -- /usr/bin/pacman -Syu` in Vetrune Terminal. Enter your password at the prompt. The terminal hides the input. The filter only changes the displayed list. Review the complete transaction in pacman and leave the terminal open until it finishes. Closing the finished terminal triggers another check. Installation and reboot are never automatic.

## Arch Linux installation walkthrough

These ten captures follow the [Arch Live installer](arch/live/README.md) in **read-only preview mode**. The example uses a simulated 64 GiB disk, automatic partitioning and ext4. The hardware, network, installation progress and result are simulated. No disk was modified.

| **1. Select the installation language** | **2. Connect to a network** |
| --- | --- |
| [![Select the installation language](docs/screenshots/arch-01-language.png)](docs/screenshots/arch-01-language.png) | [![Connect to a network](docs/screenshots/arch-02-network.png)](docs/screenshots/arch-02-network.png) |
| **3. Choose the Linux kernel** | **4. Review graphics drivers** |
| [![Choose the Linux kernel](docs/screenshots/arch-03-kernel.png)](docs/screenshots/arch-03-kernel.png) | [![Review graphics drivers](docs/screenshots/arch-04-drivers.png)](docs/screenshots/arch-04-drivers.png) |
| **5. Select optional packages** | **6. Plan partitions and the file system** |
| [![Select optional packages](docs/screenshots/arch-05-packages.png)](docs/screenshots/arch-05-packages.png) | [![Plan partitions and the file system](docs/screenshots/arch-06-disk.png)](docs/screenshots/arch-06-disk.png) |
| **7. Create a user account** | **8. Review the installation plan** |
| [![Create a user account](docs/screenshots/arch-07-account.png)](docs/screenshots/arch-07-account.png) | [![Review the installation plan](docs/screenshots/arch-08-review.png)](docs/screenshots/arch-08-review.png) |
| **9. Follow the simulated installation** | **10. Check the preview result** |
| [![Follow the simulated installation](docs/screenshots/arch-09-progress.png)](docs/screenshots/arch-09-progress.png) | [![Check the preview result](docs/screenshots/arch-10-result.png)](docs/screenshots/arch-10-result.png) |

The installer appears in Applications and starts automatically on the Vetrune Arch Live ISO. On an installed Arch Linux system, run `cargo run --release --locked -- --arch-install-preview` in the checkout for a read-only preview. Other distributions use their own installers. For the actual installation, see [bootable media](#install-an-entire-operating-system).

## What to explore

- **Desktop and windows** — Open Applications from the Dock, pin shortcuts and search with `Super+Space`. Hover over an icon to see its label above application windows. Right-click Trash in the Dock or the Files sidebar to review the item count before emptying it.
- **Notification Center** — Click the clock or bell to see the current week and notifications grouped by app. Expand a group, dismiss a message or clear a group. Click the week to open Calendar. **Do Not Disturb** silences banners while messages continue to arrive. Vetrune keeps up to 50 notifications in memory for the current session and saves only the quiet-mode preference.
- **Files and editing** — Browse folders, create files, preview content and restore items from Trash. The built-in editor provides syntax highlighting, line numbers and search.
- **Terminal** — Drag any edge or corner to resize the terminal. Use `Ctrl+,` to adjust fonts, colors, the cursor, scrollback and shell. Appearance changes apply to open windows. Start a new window to pick up a different shell or scrollback capacity.
- **System Monitor and Power** — Inspect processes and resource use, switch between aggregate and per-core CPU charts, and choose Automatic, Auto Boost, Power Saver, Balanced or Performance.
- **System Settings** — Change themes, wallpaper and display modes. In a nested Wayland session, applying a resolution resizes the desktop immediately while the host display keeps its physical mode. In a direct session, configure individual outputs, positions and refresh rates.
- **Applications** — Calendar, Notes, Mail and notifications are built in. The app store reads Debian APT, Fedora DNF or Arch pacman metadata. In narrow windows, **Categories** opens a menu with package sources and categories. The catalog, Arch update list and process table draw only visible rows. Arch users can opt into AUR search. The [Popular page](docs/platform.md#popular-applications) ranks available applications using public distribution statistics and caches results for 24 hours.
- **Language and input** — Choose English or Russian in Settings. In **Settings → Keyboard**, select the US or Russian layout, change the Caps Lock action, adjust key repeat or turn it off, and reassign or disable system shortcuts. Choose **Apply** to save your profile in `~/.config/vetrune/keyboard.json` and update the Vetrune Wayland session. The Help menu lists active shortcuts. The defaults include `Ctrl+Space` for layout switching and `Super+,` for Settings.

**Multi-GPU displays** — In a native `--drm` session, move windows between monitors connected to different GPUs, mirror the main display, or request variable refresh on supported outputs in **Settings → Displays**. Cross-GPU composition uses system memory. See the [graphics guide](GPU.md) for driver requirements and limitations.

Right-click a Dock icon and choose **Dock Settings…**, or open **System Settings → Dock**. Preview icon size, magnification, background transparency and tint on your wallpaper. Adjust the animation speed, launch bounce, app indicators and tooltips. Auto-hide lets maximized windows use the space below them. Move the pointer to the bottom center of the main display to reveal the Dock. Changes take effect immediately and are saved per user.

**System Settings → Appearance → Panels and Dock** also controls panel colors, notification backgrounds and individual menu bar items. Use **Reset Dock only** on the Dock page to leave the menu bar and notifications unchanged.

Vetrune runs its own [tray, authentication agent and permission dialogs](docs/platform.md#session-services). The tray speaks StatusNotifierItem and DBusMenu. Authorization uses the system Polkit service and PAM. Screen capture is experimental and uses the wlr backend and PipeWire.

User settings live under `$XDG_CONFIG_HOME/vetrune`, normally `~/.config/vetrune`. Terminal settings are stored in `terminal.json`. For a custom theme, copy [Iris](themes/Iris/theme.json) into a new theme directory and follow the [theme guide](THEMES.md).

## Build from source

Start in the repository root. If you need a checkout, run `git clone https://github.com/DanilaSokolov/vetrune.git` and then `cd vetrune`.

### Native Linux build

Use a current stable Rust toolchain with Cargo and Rust 2024 support. Check `rustc --version` and `cargo --version` before building. If your distribution ships an older compiler, use the container build below.

Install the build dependencies for your distribution. If you need a Rust toolchain, install [Rust via rustup](https://rustup.rs/) first. These commands cover compilation. A graphical session also needs the runtime dependencies and graphics drivers described in the [graphics guide](GPU.md).

**Debian 13**

```sh
sudo apt update
sudo apt install build-essential pkg-config libxkbcommon-dev libseat-dev \
  libinput-dev libudev-dev libdrm-dev libpam0g-dev libwayland-dev dpkg-dev
```

**Fedora 44**

```sh
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config libxkbcommon-devel \
  libseat-devel libinput-devel systemd-devel libdrm-devel pam-devel \
  wayland-devel rpm-build tar bsdtar gzip findutils file
```

**Arch Linux**

```sh
sudo pacman -Syu --needed base-devel libxkbcommon seatd libinput systemd-libs libdrm pam wayland
```

Build the desktop, compositor, viewer and lock helper as a regular user. The commands below put the executables in `target/release/`.

```sh
cargo build --release --locked
cargo build --release --locked --manifest-path compositor/Cargo.toml --features drm --target-dir target
cargo build --release --locked --manifest-path viewer/Cargo.toml --target-dir target
rustc --edition=2024 -O linux/lock-auth.rs -o target/release/lock-auth
```

For a windowed smoke check, run `VETRUNE_BIN_DIR="$PWD/target/release" ./linux-native.sh` from an existing Linux desktop. To create installable packages, choose the command for your host.

| Host | Build command | Output directory |
| --- | --- | --- |
| Debian 13 | `bash linux/packages/build.sh "$PWD/target/release" "$PWD/dist" 0.11.3 1 deb` | `dist/` |
| Fedora 44 | `bash linux/packages/build.sh "$PWD/target/release" "$PWD/dist" 0.11.3 1 rpm` | `dist/` |
| Arch Linux | `(cd arch && makepkg -s)` | `arch/` |

On Arch, you can go straight to `makepkg -s`. The [PKGBUILD](arch/PKGBUILD) compiles the binaries and authentication helpers from the local checkout. Run it without `sudo`.

### Build packages in Docker

GitHub Actions runs the same [packaging script](linux/packages/ci.sh) in three distribution containers on pushes, pull requests and manual dispatches. To reproduce a build locally on an x86_64 Docker host, select one of these pairs.

| Target | Container image |
| --- | --- |
| `debian` | `rust:slim-trixie` |
| `fedora` | `fedora:44` |
| `arch` | `archlinux:base` |

```sh
target=debian
image=rust:slim-trixie
out=$(mktemp -d)
docker run --rm --platform linux/amd64 \
  -v "$PWD:/source:ro" -v "$out:/out" \
  "$image" bash /source/linux/packages/ci.sh "$target"
(cd "$out" && sha256sum -c SHA256SUMS)
printf 'Packages in %s\n' "$out"
```

## Install on Linux

Use a package that matches your installed distribution and CPU architecture. If you downloaded a workflow artifact, extract the ZIP, enter the extracted directory and run `sha256sum -c SHA256SUMS`. For a local build, enter the output directory from the build step. The examples below use version `0.11.3-1`. Substitute the filename from your build if it differs.

### Debian 13

```sh
sudo apt install ./vetrune-desktop_0.11.3-1_amd64.deb
```

### Fedora 44

```sh
sudo dnf install ./vetrune-desktop-0.11.3-1.x86_64.rpm
```

### Arch Linux

```sh
sudo pacman -U ./vetrune-desktop-0.11.3-1-x86_64.pkg.tar.zst
vetrune-desktop --check
```

### Graphical installer for Debian and Fedora

You can use the bundled `.run` installer instead of the package manager commands above. In your existing graphical session, choose the matching installer and run it as your normal user. For Fedora, change `Debian` to `Fedora` in the filename.

```sh
installer=./Vetrune-Debian-0.11.3-1-x86_64.run
chmod +x "$installer"
"$installer" --check
"$installer"
```

When launching the wizard from another desktop, the host session needs `pkexec` and an active Polkit authentication agent. Vetrune starts its own agent during login. It checks the distribution and embedded package, then offers kernel, driver and application choices. Review the planned changes before approving the system prompt.

### Start your first session

Save your work and sign out. In the login screen's session menu, choose **Vetrune Desktop** and sign in. If the option is missing, check that the package installed `/usr/share/wayland-sessions/vetrune.desktop` and that your display manager lists Wayland sessions. You can select your previous desktop again on the next login.

See the [Debian and Fedora packaging guide](linux/packages/README.md) and [Arch Linux instructions](arch/README.md) for details.

### Install an entire operating system

| [Debian 13 Live](linux/live/debian/README.md) | [Fedora 44 Live](linux/live/fedora/README.md) |
| --- | --- |
| [![Debian kernel choices](docs/screenshots/debian-kernel.png)](docs/screenshots/debian-kernel.png) | [![Fedora kernel choices](docs/screenshots/fedora-kernel.png)](docs/screenshots/fedora-kernel.png) |
| Choose the standard or real-time kernel. The Vetrune wizard handles disk layout and account creation. | Choose the standard or debug kernel. Vetrune hands disk layout and account creation to Anaconda. |

**Walk through the installer without a USB stick.** These screenshots come from the read-only previews. Run either command in a Linux graphical session after building the current source. The previews simulate Wi-Fi, hardware and package choices. Debian uses a simulated 64 GiB disk. Fedora stops before launching Anaconda.

```sh
target/release/desktop --debian-install-preview
target/release/desktop --fedora-install-preview
```

The [live installation guides](linux/live/README.md) cover installing an entire operating system from bootable media. The package workflows above do not build ISOs. Use a disposable virtual disk for a first installation. Partitioning can erase existing data.

For **Arch Linux x86_64**, build a local package with `makepkg -s` as described above. From the repository root on an Arch Linux build machine, install the ISO tools and run the following commands.

```sh
sudo pacman -Syu --needed archiso grub freetype2 ttf-dejavu mtools libisoburn
cargo build --release --locked --manifest-path arch/live/installer/Cargo.toml --target-dir arch/live/installer/target
package=$(cd arch && makepkg --packagelist | grep '/vetrune-desktop-[0-9].*-x86_64\.pkg\.tar\.zst$' | head -n 1)
sudo ./arch/live/build-iso.sh "$package" /var/tmp/vetrune-iso
```

Boot the resulting ISO in UEFI mode with Secure Boot disabled. The [Arch installer](arch/live/README.md) requires network access and an empty internal drive of at least 32 GiB. Back up your files first. The installer is designed for a fresh installation. It does not preserve existing partitions or set up dual boot. Check the target drive and partition plan carefully before confirming. When the installation completes, remove the live medium and reboot.

## Vetrune Diagnostics

Open **Settings → General → Diagnostics** or run `desktop --diagnostics`. Check components, review recent events and crashes, then preview the JSON report. Save or copy the preview after reviewing it. Opening GitHub is a separate action that pre-fills a template with the version and build. It does not attach the report or submit an issue.

From a local TTY, use the same Linux account as the desktop. The CLI also works when the shell cannot start.

```sh
vetrune-diag status
vetrune-diag logs --component compositor --limit 50 --follow
vetrune-diag crashes
vetrune-diag gpu
vetrune-diag power
vetrune-diag debug on
vetrune-diag debug off
vetrune-diag report --preview
vetrune-diag report
```

`report` saves a new snapshot. `report --preview` prints it without saving. The report includes system and build information, available GPU and display details, power, memory, component status and recent event codes. Missing hardware data is normal in containers. Debug and trace events stay enabled until `debug off`.

The shared Rust logger writes structured events asynchronously. It keeps up to three 2 MiB files under `$XDG_STATE_HOME/vetrune/diagnostics` (default `~/.local/state/vetrune/diagnostics`) and also sends event codes to journald when available. Saved reports are in `reports/`. The latest 20 local Rust panic records can include a stack and the last 40 events. Stripped binaries may lack symbols. For native crashes, Diagnostics reads available systemd-coredump metadata for the current user. It never opens a memory dump. Reports exclude stacks, process IDs, raw messages, file paths and command lines. Nothing is uploaded automatically.

## Development

New to Vetrune? Read the [contributing guide](CONTRIBUTING.md) or pick a [good first issue](https://github.com/DanilaSokolov/vetrune/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22).

### Release channels

- **Nightly** tracks the latest successful `main` build. All three distribution workflows must succeed for the same commit. A newer push supersedes an unfinished nightly. Nightly builds update one prerelease and leave the latest stable release unchanged.
- **Stable** builds all three packages from a version tag such as `v0.11.3`. The tag must match `pkgver` in [arch/PKGBUILD](arch/PKGBUILD). The filenames include the package revision from `pkgrel`. To publish, tag the intended commit and push that tag, for example `git tag -a v0.11.3 -m "Vetrune 0.11.3"` followed by `git push origin v0.11.3`. Use a new version for the next stable release.

The workflows inspect package contents and checksums. Booting the installed desktop is a separate manual check.

### Building Vetrune applications

[Write your first Vetrune app in 10 minutes](docs/sdk.md). Use the [Vetrune SDK](sdk/) to generate an independent Rust project. The [platform guide](docs/platform.md) covers Vetrune UI, AccessKit and Orca, the XDG FileChooser backend, and the Metal and Vulkan rendering paths. Linux users can check AT-SPI or start an installed copy of Orca in **Settings → Accessibility**.

### Project structure

| Path | Purpose |
| --- | --- |
| [src](src/) | Desktop shell, applications and Rust utilities |
| [SDK](sdk/) | Rust project generator and application template |
| [Vetrune UI](ui/) | Reusable egui widgets, vector icons, palettes and window controls |
| [compositor](compositor/) | Smithay compositor, input handling and DRM/KMS backend |
| [viewer](viewer/) | Native wgpu viewer and rendering code shared with direct mode |
| [shared](shared/) | Display geometry, layer transport and preference storage |
| [locales](locales/) | English and Russian interface strings |
| [linux](linux/) and [arch](arch/) | Sessions, packages and live installation tools |

Use the checked-in lockfiles when checking a change on Linux.

```sh
cargo check --locked
cargo check --locked --manifest-path compositor/Cargo.toml --features drm
cargo check --locked --manifest-path viewer/Cargo.toml
```

When reporting a graphics issue, include the launch mode, distribution, GPU, driver and display resolution. Remove identifying details from logs. The [Russian manual](README.ru.md) covers application settings, keyboard shortcuts, fingerprint authentication and known limitations in more detail.

## TODO

See the [desktop usability checklist](TODO.md) for the proposed milestones. The version numbers describe a working plan and may change after testing.

- [x] Add a Network overview and switch the visible audio mixer to event-driven updates.
- [ ] Verify Wi-Fi, Ethernet, captive portals and recovery after suspend on physical hardware.
- [ ] Measure idle audio CPU usage and wakeups on a laptop with PulseAudio and PipeWire.
- [x] Connect, pin, reopen and disconnect shared folders in [Vetrune Places](#vetrune-places).
- [x] Print documents and manage printers and jobs in [Vetrune Print](#vetrune-print).
- [x] Scan one or more pages to a PDF.
- [ ] Verify network and USB printers, duplex output and scanners on physical devices.
- [x] **v0.12.0** — discover nearby devices and transfer a file with both users' consent in [Vetrune Nearby](#vetrune-nearby).
- [ ] Verify Nearby on physical Wi-Fi and Ethernet networks, including suspend and network switching.
- [x] **v0.13.0** — add projector mirroring and class sharing for a window or display.
- [ ] Verify projector rollback on physical monitors and measure display sharing on classroom Wi-Fi.
- [x] **v0.14.0** — switch between home, school and office settings and integrate SSH with Files.
- [x] **v0.15.0** — local Git snapshots and offline launch for supported built-in apps.
- [ ] Resolve remote profile conflicts and verify per-app VPN routing and DNS on disconnect.
- [ ] **v1.0.0** — verify accessibility, security, everyday tasks and battery use on physical hardware.

### Distribution and wallpapers

- [ ] Verify clean installs of both packages with yay and paru, then publish the [reviewed AUR recipes](arch/REPOSITORY.md) for `vetrune-desktop-git` and `vetrune-desktop-bin`.

- [x] [Build the optional HD pack](tools/wallpapers/README.md) with all 35 wallpapers at Full HD, 2K, 2K+, 4K and 5K.
- [ ] Check cropping and sharpness on physical displays at each resolution, including 16:10 laptops.

## License

Vetrune's original code and documentation are available under the [MIT License](LICENSE). The compositor incorporates code from Smithay's Smallvil example. Its [original MIT notice](compositor/LICENSE-Smithay.txt) is preserved. Third-party dependencies and locally supplied fonts, icons and themes retain their respective licenses.
