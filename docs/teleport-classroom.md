# Vetrune Teleport for a classroom

**Experimental.** Show one Wayland window to up to 30 browser connections on a trusted local network. The presenting computer runs Vetrune. Students use a browser. The class can watch slides or a demonstration. There is no remote input, sound, clipboard sharing or cloud relay.

Vetrune v0.11.0 supports invitations without certificate setup. The v0.10.0 release requires managed HTTPS. [Paired sharing](window-handoff.md) remains available for one Vetrune viewer.

## Start and end a lesson

1. Open **Window → Vetrune Teleport → Classroom**. Select the local network and a window. Review the still preview, including any private information drawn inside the app.
2. Click **Start class** and **Save invitation**. Send `~/Downloads/Vetrune-Class-*.html` through an authenticated school channel. Students download and open the local file in desktop Chrome or Chromium. If the school manages certificates, give students the displayed HTTPS link instead. In both cases, provide the eight-digit code separately.
3. Watch the counter. **Close admission** prevents new joins. Admission also closes after five minutes, at 30 viewers, or after 60 failed attempts. Five incorrect entries block that source IP for this invitation. **Reopen with a new code** resets the invitation when a seat is available.
4. **Pause** stops capture and clears the supplied viewer while keeping connections. **Resume** restarts capture. Closing admission or rotating the code leaves existing viewers connected. If you suspect an unexpected viewer, end the class and start a fresh one.
5. **Stop sharing** or close Teleport to disconnect everyone and close the local server. Minimizing Teleport keeps the lesson active. A lock, loss of the selected interface or closure of the source window ends the session when detected.

## Set up the presenting computer

Use a managed network with direct IPv4 connectivity and a stable address for the presenter. Guest Wi-Fi with client isolation will block connections. Allow UDP 39743 for invitations or TCP 39743 for managed HTTPS from the classroom subnet only. Do not forward it through a router. The server binds to the selected interface and address. It checks local peers and uses direct routing with a one-hop TTL. A bridged LAN can extend beyond a room.

### Default invitation

When both files below are absent, the [presenter](../src/teleport/classroom/invitation.rs) creates a short-lived certificate in memory. The HTML contains the viewer, local IP and SHA-256 certificate hash. The browser checks the hash via [WebTransport](https://www.w3.org/TR/webtransport/#configuration) before sending the code over QUIC. The file contains neither the key nor the admission code. Each lesson needs a fresh file. Rotating the code within a lesson keeps its file valid.

The HTML file contains executable code and establishes trust. Only open files received from a trusted presenter. A substituted file can steal the code. Never distribute invitations over unauthenticated HTTP. Verify the sender before granting local network access. If policy blocks local files, WebTransport or UDP, use managed HTTPS. Keep browser security checks enabled.

### Optional managed HTTPS

To keep browser links, provision both files in `$XDG_CONFIG_HOME/vetrune/teleport/` (usually `~/.config/vetrune/teleport/`). Incomplete or invalid configuration stops setup.

| File | Requirements |
| --- | --- |
| `classroom.crt` | PEM chain, server certificate first. Its IP subject alternative name must match the selected IPv4 address. Student browsers must trust the issuer. |
| `classroom.key` | Matching unencrypted PEM private key, owned by the presenter, mode `0600` or `0400`. Keep it on this machine only. |

Use the school's existing trust policy. Never ask students to bypass a certificate warning or install a certificate from a class link. Check the certificate chain, address and expiry if the page fails to open. A DHCP address change may require a replacement certificate. There is no plaintext fallback.

## What runs and when

Teleport has no login daemon. While the selector is open it refreshes the local window list and interfaces every 1.2 seconds. The preview reads one frame locally. Only **Start class** opens a listener for the selected transport. An empty or paused class still checks the session and source, but stops continuous capture. Closing admission leaves the server up until the presenter ends the class.

The [host](../src/teleport/classroom.rs) encodes a changed frame once. Each viewer acknowledges one frame before receiving another. Slow viewers skip intermediate frames. The sender targets up to five frames per second and adjusts the interval for the encoded size and audience. This is pacing for slides, with no guaranteed bandwidth ceiling or video frame rate.

The [embedded viewer](../src/teleport/classroom/viewer.html) uses WebTransport for invitations and a same-origin secure WebSocket for managed HTTPS. The server checks the invitation before sending pixels. The shared code grants access to whoever holds it on the permitted network. It cannot identify a particular student or prevent recording. Screenshots of the presenter controls can expose the code. Avoid sensitive material inside the selected window.

## Verification

On an isolated network, 30 Chromium tabs connected with an invitation and the 31st was refused. The browser displayed a selected window and exercised pause, resume and stop. An incorrect code and a previous lesson’s file failed. The managed path was previously checked with 30 Rust clients and Chromium using a trusted lab issuer. Chromium ran without its process sandbox in a disposable container with certificate checks enabled. Keep normal browser protections enabled. Thirty physical devices, Wi-Fi congestion and battery use still need field tests.

## Коротко для преподавателя

Откройте **Окно → Vetrune Teleport → Класс**, выберите окно и нажмите **Начать урок → Сохранить приглашение**. Отправьте HTML-файл через доверенный школьный канал. Ученики скачивают его и открывают в Chrome или Chromium. Код из восьми цифр сообщите отдельно. Вход открыт пять минут. Для нового урока сохраните новый файл. Если школа использует доверенный сертификат, передайте ссылку вместо файла. По окончании урока остановите показ. Сворачивание Teleport сохраняет показ.
