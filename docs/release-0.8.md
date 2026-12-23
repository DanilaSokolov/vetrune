# Vetrune 0.8 release guide

Keep another login session available while evaluating direct DRM output.

## USB storage in 0.8.1

Connect a flash drive or external USB SSD while the desktop is unlocked.
Open **Files → Removable drives** to browse the mounted volumes. To mount
drives manually, turn off automatic mounting in **Settings → General**.

Choose **Safely Remove** to review the partitions on the drive. Wait for
confirmation before disconnecting it. If the drive is busy, finish any
transfers and close files or terminals using the drive, then retry.
See [UDisks2 requirements and limitations](platform.md#removable-storage).

## Session and window management

The compositor restarts a failed desktop shell while existing clients stay
connected. Repeated failures within a minute lead to a minimal recovery
screen with a terminal, retry, lock and logout controls. If that screen also
fails, automatic retries stop. A compositor crash still ends the Wayland session.

After a normal logout, choose **Reopen previous apps** from the desktop menu.
Vetrune saves one placement per supported built-in app in `last-session.json`
in its user configuration directory. This records the app ID, workspace,
geometry, maximized and minimized state. Documents, terminal commands, titles
and unsaved edits are excluded. Save your work before logging out.

| Default shortcut | Action |
| --- | --- |
| Super + 1 through 4 | Select a workspace |
| Super + Left or Right | Cycle workspaces |
| Super + W, then Escape | Open and leave the window overview |
| Super + [ or ] | Tile the focused window on the left or right |

The **Window** menu moves a window to another workspace and offers half-
and quarter-screen layouts. Existing custom keyboard profiles may need new
bindings in **Settings → Keyboard**. Wayland portal dialogs can attach to a
parent through an exported Wayland handle. X11 transient parenting remains
limited. See [the portal implementation notes](platform.md).

## Laptops

**Settings → Touchpad** adjusts pointer speed, tap to click, natural scrolling,
typing suppression and three-finger gestures on supported libinput devices.
Swipe sideways to switch workspaces, up for overview and down to return.
The compositor applies these changes in a native DRM session.

**Settings → Power** offers optional idle locking. It defaults to off, with
a 15-minute interval when enabled. Suspend and hibernate require logind
support and confirmation that Vetrune accepted the lock request. For system
sleep the compositor requests a delay inhibitor and waits up to four seconds
for a lock frame. A system sleep deadline can expire before that frame arrives.
Verify all monitors, lid close, resume, PAM unlock and battery life on each
target laptop before relying on this path.

## Security and permissions

Open **Settings → Security** or run `desktop --security` inside the session.
Vetrune Keyring manages the default collection of a running
[Secret Service](https://specifications.freedesktop.org/secret-service/latest/)
provider. Locking the shared collection can affect other applications.
Settings displays labels for the Store's credentials for this user and machine
and asks before deletion. Password values are never displayed on this page.

The Store defaults to **Never**. A temporary password expires after 15 minutes
and is checked against the session lock marker before reuse. **Always** requires
an unlocked collection and is disabled in Docker and demo mode. The desktop
does not bundle a keyring daemon. A provider's access policy determines which
other programs in the session can read stored credentials.

The [portal permission store](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.PermissionStore.html)
lists saved decisions by table, resource and application. Revoking a decision
removes that entry. An app may ask again. Existing device connections, Unix
file permissions and system-wide policies are outside this control.

## Update Center

Open the desktop menu, **App Store → Update Center**, or `desktop --updates`.
Review transactions in Terminal. System updates require fresh authentication.
The last 25 operation names, timestamps and outcomes are kept locally.

| System | Check | Transaction |
| --- | --- | --- |
| Arch Linux | `checkupdates` using a separate database, optional `arch-audit` advisories | `pacman -Syu` |
| Debian | [APT](https://manpages.debian.org/trixie/apt/apt-get.8.en.html) simulation against local indexes | Refresh indexes with `apt-get update`, then run `apt-get upgrade` |
| Fedora | [DNF5 repoquery](https://dnf5.readthedocs.io/en/latest/commands/repoquery.8.html) against enabled repositories | `dnf5 upgrade` |

Fedora support here covers system updates. The application catalog still
targets Arch and Debian. AUR packages require separate review. When available,
`fwupdmgr` provides a firmware check and a separately confirmed update.
Connect AC power and follow device-specific reboot instructions.

## Arch distribution

See [the Arch packaging guide](../arch/REPOSITORY.md) for both AUR recipes,
the stable release artifact and the local signed pacman repository helper.
The binary recipe stays on the last verified release until a new package
digest is available. Publishing to AUR, distributing the public key and
hosting a signed repository are separate maintainer steps.
