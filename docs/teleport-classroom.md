# Vetrune Share and classroom presentation

Vetrune Share is an opt-in, local-network presentation tool. It can publish
one selected Wayland window, or a selected display, to browser viewers on the
same directly reachable IPv4 network. The presenter keeps control of the
source. The service has no cloud relay and does not provide remote input,
audio, clipboard or file transfer.

The class capacity is 30 admitted browser viewers. This is an implementation
limit. Real classroom capacity depends on the network and presenter hardware. The current verification covered one
Chromium viewer on an isolated Docker network for a display and a separate
terminal window. Thirty viewers, physical Wi-Fi, and a physical projector
still require field testing.

## Start a classroom session

1. Click the top-bar monitor icon and choose **Present to class**, choose the local Wi-Fi or Ethernet
   interface, then select one window or one display.
2. Review the local preview. It is the last opportunity to notice private
   content before a viewer is admitted.
3. Press **Start class**. In invitation mode, use **Save invitation** and
   transfer the generated `Vetrune-Class-*.html` through a trusted school
   channel. Tell students the eight-digit admission code separately.
4. Students open the file in a desktop Chromium or Chrome browser. The file
   contains the local address and certificate fingerprint, but not the
   admission code or the private key.
5. Use the viewer count, **Close admission**, **Pause**, **Resume**, and
   **Stop sharing** controls from the presenter window. Closing admission
   blocks new viewers while existing viewers can finish the current session.

The invitation is valid for five minutes. Each source address gets at most
five failed code attempts. After 60 failed attempts across the invitation, the
invitation closes. Admission also closes when 30 viewers are admitted.
Reopening admission creates a new code.

When a display is selected as the source, the class starts paused. Resume it
only after checking the whole display. A selected window keeps other windows
out of the capture. A full-display source can expose windows behind the
presenter controls, so close private documents first.

## Join a class

Open **Vetrune Share → Join a class**. Choose a trusted invitation HTML file, or enter
the teacher's local HTTPS address. The presenter's address must be directly reachable on the same LAN. Vetrune
rejects an address outside the local network.

The invitation transport uses WebTransport over QUIC on UDP port `39743`. The
embedded browser page has no CDN, analytics, fonts or external assets. It pins
the SHA-256 fingerprint supplied in the invitation before sending the code.
The viewer is read-only and acknowledges each frame before requesting the
next one.

## Set up the presenting computer

Allow inbound UDP 39743 for invitation mode or TCP 39743 for managed HTTPS from the classroom subnet only. No certificate setup is required for an invitation.

### Managed HTTPS mode

Schools that already operate a trusted certificate authority can configure:

```text
$XDG_CONFIG_HOME/vetrune/teleport/classroom.crt
$XDG_CONFIG_HOME/vetrune/teleport/classroom.key
```

When `XDG_CONFIG_HOME` is unset, the directory is
`.config/vetrune/teleport/` under the user's home. `classroom.crt` must
contain a PEM certificate chain whose first certificate has the selected local
IPv4 address in its subject alternative names. `classroom.key` must match the
certificate, be owned by the presenter, and have no group or world
permissions. The private key is loaded for the active lesson only.

With this configuration the presenter advertises HTTPS on TCP port `39743`.
An incomplete or invalid certificate pair stops setup. Browsers must already
trust the issuing authority. Do not ask students to bypass a browser
certificate warning or install a certificate from a classroom link.

## Projector mode

The **Projector** tab is a local display operation. It requires the native
display compositor and `VETRUNE_NATIVE_DISPLAYS=1`. Choose a secondary output
and start presentation to mirror the primary display onto it.

The layout is a temporary compositor transaction. Vetrune keeps the previous
layout in the compositor, renews the rollback lease while the projector is
active, checks the session epoch, and calls `Revert` when the user stops,
locks the session, disconnects the Share lease, or the display transaction
fails. It does not write the temporary mirror layout to the persistent
display profile. A display hot-unplug or a changed display generation ends the
presentation safely.

Projector mode does not open a network listener and does not share pixels with
browser viewers. Browser classroom sharing and local projector mirroring are
separate operations.

## Runtime behavior

While the source selector is open, Teleport refreshes the local window and
interface lists about every 1.2 seconds. The preview shows a local frame. The classroom listener is created only after the presenter accepts the
preview; no classroom network service runs merely because Teleport is open.

An empty or paused class still checks the selected source, the local network
and the session lease, but it stops continuous capture. Pause sends a paused
state to connected viewers and keeps their connections; Resume starts capture
again. Closing admission leaves the running lesson available to current
viewers until the presenter stops it or a safety check ends it.

The host encodes each changed frame once. Every viewer acknowledges a frame
before receiving another, so a slow viewer skips intermediate frames instead
of creating an unbounded queue. Capture is paced for slide sharing and adapts
to the encoded size and audience; it is not a guaranteed video frame rate or
bandwidth service. Invitation mode uses WebTransport, while managed HTTPS
uses a same-origin secure WebSocket.

## Network boundaries

Vetrune binds the selected local interface and checks that every peer remains
inside the selected LAN. The classroom transport uses a one-hop TTL and does
not route through a relay or cloud service. Guest Wi-Fi client isolation,
firewall rules, VPN-only routes and routed subnets can prevent a connection.
Do not forward port `39743` through a router.

The presenter checks the selected interface during the session. Losing that
interface, changing the local network, stopping the Share lease, locking the
session or closing the source ends the presentation. Closing the presenter
window also shuts down the listener and connected viewers.

## Security notes

- The HTML invitation is executable browser content. Open it only when it
  came from the expected presenter through a trusted channel.
- Give the admission code to students through a separate channel. Possession
  of both the file and the code grants access to the selected source while
  the invitation is open.
- The code identifies the invitation, not a particular student. Browser
  recording and screenshots cannot be prevented.
- The viewer receives only the selected window or display. Remote input,
  clipboard, sound and file access are not implemented.
- Keep the classroom private key on the presenter. Never put it in an
  invitation, repository, shared folder or classroom chat.
- Treat the display preview as a privacy check. Notifications and other
  windows can still be visible when the whole display is selected.

Screen capture composites the visible application surfaces on the selected output. Hardware cursors, server-side decorations, compositor effects and third-party layer-shell panels may be missing. The Share window itself is excluded, exposing any windows behind it.

## Current verification boundary

Earlier window-only checks connected 30 Chromium tabs with an invitation and rejected a 31st. Managed HTTPS was checked with 30 synthetic clients and Chromium. These checks predate display sharing and do not measure performance on 30 physical computers.

The isolated Docker check exercised one Chromium browser viewer, the selected
screen path, the selected terminal-window path, frame updates, pause/resume
and stopping the lesson. It did not verify 30 simultaneous viewers, physical
projectors, physical Wi-Fi congestion, client-isolated school networks, OBS,
browser variants, battery use, or hardware capture behavior on AMD, Intel or
NVIDIA GPUs.

Paired Teleport sharing between two Vetrune sessions remains documented in
[window-handoff.md](window-handoff.md). It is a separate one-peer workflow.

## Коротко для преподавателя

Нажмите значок монитора на верхней панели и откройте **«Показать классу»**, выберите окно или экран и проверьте
предпросмотр. Нажмите **Начать урок**, сохраните HTML-приглашение и передайте
его ученикам по доверенному каналу. Восьмизначный код сообщите отдельно.
Ученики открывают файл в Chrome или Chromium. Для нового урока создайте новое
приглашение. Кнопка **Закрыть вход** запрещает новых зрителей, а
**Остановить показ** завершает соединения.

Режим **Проектор** зеркалирует выбранный локальный дисплей и не отправляет
изображение по сети. Для него нужен нативный режим управления дисплеями.
