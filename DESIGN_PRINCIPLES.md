# Vetrune UI design principles

This document defines the review bar for the shell and its built-in apps. It
describes the behavior visible in the current source tree. A checklist item is
not considered complete until it has been exercised on a real session with
keyboard input, RU and EN selected, and the smallest and largest supported
window sizes.

## Principles

### Put the user's task first

The first screen should name the everyday action. Use “Connect network folder”
or “Share with class” before protocol names and implementation details. A
normal path should take one or two deliberate clicks after the initial setup.
Technical details belong under “Advanced”, in a diagnostic disclosure, or in a
copyable command.

### Make state and recovery visible

Every operation that can take time runs outside the egui thread. Show a busy
state, the current result, a useful error, and an available retry or cancel
action. Actions that alter networking, displays, printers, files, or sharing
must have an explicit stop or restore path. Do not report success until the
backend has confirmed it.

### Prefer reversible changes

Preview a display or sharing change before making it public. Keep the original
display, network, proxy, and printer state for the lifetime of a temporary
context. Destructive actions need a confirmation and must identify the exact
target. Leaving a context must not disconnect unrelated user resources.

### Keep background work quiet

Use event subscriptions and bounded worker requests. A hidden page must stop
polling and animation. A clock without seconds should not repaint every second.
An animation should request its next frame only while its visual state changes.
Long text, terminal scrollback, thumbnails, and font glyphs need bounded or
evicting caches.

### Keyboard and assistive access are part of the UI

Every actionable control needs a visible label, an egui semantic description,
keyboard focus, an activation key, and a focus result after a modal closes.
Focus order follows the visual order. Escape cancels a modal. Enter activates
the primary action when a text field is complete. A color, icon, hover state, or
tooltip cannot be the only way to understand a control.

The current accessibility page checks the D-Bus accessibility bus and can start
Orca. It does not prove that every custom control in every app exposes a useful
AccessKit tree. The checklist below therefore requires an actual screen-reader
pass.

### Keep language and scale independent

All user-facing strings belong in the locale tables. RU and EN translations
must retain the same meaning, including warnings and failure states. Layouts
must survive longer Russian labels, keyboard navigation, fractional scale, and
window sizes from 100% Full HD through 200% HiDPI. Do not encode a translation
in a tooltip-only path.

### Make privacy boundaries explicit

The UI must say what is shared, who can see it, how long access lasts, and how
to stop it. Never persist passwords, tokens, private keys, or invitation codes.
Use argv arrays for system commands, validate profile names, and keep diagnostic
output free of secrets. A local-network claim must be checked by the transport,
not inferred from two devices having the same Wi-Fi name.

## RU/EN glossary

Use these forms in first-level UI. Protocol names such as SMB, SFTP, VPN, SSH,
and CUPS remain technical labels in the advanced view.

| Russian | English | Use |
| --- | --- | --- |
| Подключить сетевую папку | Connect network folder | Files and Places primary action |
| Сетевые папки | Network folders | Network mode and Files section |
| Устройства рядом | Nearby devices | Local file transfer |
| Показать классу | Present to class | Share entry action |
| Подключиться | Join a class | Share viewer action |
| Проектор | Projector | Presentation output |
| Только просмотр | View only | Share permission |
| Завершить показ | Stop sharing | Share and Teleport stop action |
| Рабочее подключение | Work connection | Network mode card |
| Дом | Home | Network mode |
| Школа | School | Network mode |
| Офис | Office | Network mode |
| Рабочий VPN | Work VPN | Network mode option |
| Принтер по умолчанию | Default printer | Network mode and Print |
| Дополнительно | Advanced | Technical details disclosure |
| Проверить подключение | Check connection | Network diagnostics |
| Повторить | Retry | Recoverable failure |
| Отмена | Cancel | Modal cancellation |
| Сохранить | Save | Persisting a user edit |
| Извлечь | Eject | Removable storage |

## Implementation audit checklist

The status below records review work that still needs evidence. It does not
claim that a feature is absent when the source only lacks a physical-hardware
check.

### Shell, launcher, Dock, and notifications

- [ ] Open Applications, search, switch windows, and launch an app using only
  the keyboard. Confirm focus is visible and returned after closing the app
  launcher.
- [ ] At 100%, 125%, 150%, and 200% scale, verify Dock hover labels, menu bar
  actions, window buttons, and notification center remain inside their bounds.
- [ ] Trigger a notification from a built-in app while a modal is open. Verify
  the banner does not steal focus and that opening its action has an accessible
  name.
- [ ] Start and stop a class presentation. Confirm notification banners are
  suppressed only for the presentation lease and are restored after stop or a
  crash.

### Files, Places, Nearby, Print, and removable devices

- [ ] Create, rename, move, delete, restore, and permanently remove a file with
  keyboard focus and a clear confirmation for irreversible actions.
- [ ] Connect SMB, SFTP, WebDAV, and NFS from the Places dialog. Test bad host,
  bad path, missing SSH known-hosts, cancelled password entry, Wi-Fi loss, and
  safe disconnect.
- [ ] Confirm that passwords and mounted-share configuration never appear in
  logs, notifications, URLs, or the saved Places label.
- [ ] Send one file in Nearby and verify recipient consent, progress, cancel,
  hash verification, no overwrite, and behavior after a network change.
- [ ] Print a document, pause and cancel a job, select a user default printer,
  and scan multiple pages to PDF. Test a printer disappearing during a job.
- [ ] Attach and remove a USB drive and an external SSD. Verify automatic
  mount, safe eject, busy-volume errors, and keyboard access in Files.

### Settings, Network, Power, Display, Bluetooth, and audio

- [ ] Switch RU/EN in Settings and reopen every built-in page. Check that a
  longer translated label never clips or changes the meaning of a warning.
- [ ] In Network settings, test Wi-Fi, Ethernet, VPN, proxy, connectivity
  details, and recovery after NetworkManager restart and suspend.
- [ ] In the Work connection card, select an existing connection, VPN,
  user-level printer, and saved Place. Verify the context runs asynchronously,
  does not store proxy credentials, and restores the exact previous state.
  Current implementation records Place names and leaves the actual mount to
  Files with confirmation. This is intentional and must remain visible to the
  user.
- [ ] Test Home, School, and Office with a WireGuard connection and an ordinary
  VPN. Confirm that a failed step rolls back only changes made by that context.
- [ ] Change display resolution, scale, refresh rate, VRR, mirror layout, and
  hot-plug state. Verify a failed layout expires back to the previous layout.
- [ ] Switch power profiles on AC and battery. Measure idle CPU, wakeups,
  display refresh, audio activity, suspend, lid close, and resume on physical
  ThinkPad, ASUS, Dell, and AMD/Intel/NVIDIA hardware.
- [ ] Connect a Bluetooth headset and microphone. Test profile changes,
  reconnect, default output, per-application volume, and a missing PipeWire
  service.

### Terminal, Editor, Notes, Calendar, Mail, Store, and Monitor

- [ ] Open Terminal settings and profiles with the keyboard. Save, edit,
  remove, and connect a profile without losing focus or silently changing a
  different profile.
- [ ] For SSH, verify `StrictHostKeyChecking=ask`, changed-host-key failure,
  timeout, non-default port, and a visible error. For containers, verify the
  target is validated and that the session does not claim network isolation it
  does not provide.
- [ ] Use “Open in Files” from an SSH profile. Confirm it creates an SFTP
  bookmark only after the user action and never writes the SSH password.
- [ ] In Terminal and Editor, open a long file or long scrollback, change the
  font and scale, use Russian input, and leave the window idle. Check that
  syntax/layout caches are bounded and the cursor timer stops when unfocused.
- [ ] In Notes, create, select, rename, and delete notes with the keyboard. In
  Calendar and Mail, check empty, offline, and error states without blocking
  the shell.
- [ ] In Store, verify repository refresh, install, update, password prompt,
  progress, cancellation, and an actionable failure on Debian, Fedora, and
  Arch. Never show a package-manager secret in the terminal or notification.
- [ ] In System Monitor, pause/resume sampling, switch CPU/GPU views, and end
  a process. Confirm hidden tabs stop sampling and the confirmation names the
  process and PID.

### Vetrune Share, Teleport, and Projector

- [ ] Select one window and verify the preview contains only that surface.
  Select “Entire display” and confirm the warning is shown before start because
  windows behind Share can be visible. Sharing starts paused.
- [ ] Verify view-only access, a five-minute invitation code, the local-link
  boundary, the 30-viewer limit, stop from the presenter indicator, and stop on
  lock or lease loss. Confirm no invitation code or PIN is persisted.
- [ ] Check that a projector transaction restores connector, mode, position,
  mirror, and VRR choices after stop, hot-unplug, failed apply, or presenter
  crash.
- [ ] Test browser, OBS, XWayland, multiple monitors, fractional scale, weak
  Wi-Fi, and Ethernet. The repository still needs physical measurements for
  latency, CPU, bandwidth, and battery. ScreenCast and RemoteDesktop portal
  compatibility also remains an explicit TODO.
- [ ] Exercise keyboard focus and a screen reader through source selection,
  admission, pause, resume, copy-link, and stop. The current code labels the
  indicator and window controls, but that alone is not an AccessKit audit.

## Definition of done

A built-in workflow is ready for release when its checklist has a recorded
result on the supported desktop backends, its RU/EN strings are present, its
failure and cancellation paths are reachable by keyboard, and its privacy
boundary is visible before the operation starts. Docker or Xvfb previews can
catch layout and basic state regressions. They cannot replace checks involving
real GPUs, NetworkManager, PipeWire, CUPS, Bluetooth, suspend, battery, or
multiple physical monitors.
