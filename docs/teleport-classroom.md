# Vetrune Teleport for a classroom

**Experimental.** Show one Wayland window to up to 30 browser connections on a trusted local network. The presenting computer runs Vetrune. Students use a browser. The class can watch slides or a demonstration. There is no remote input, sound, clipboard sharing or cloud relay.

For a single Vetrune viewer, use [paired sharing](window-handoff.md) instead. It requires no school certificate.

## Start and end a lesson

1. Open **Window → Vetrune Teleport → Classroom**. Select the local network and a window. Review the still preview, including any private information drawn inside the app.
2. Click **Start class**. Give students the displayed HTTPS address and the eight-digit code separately. The link contains no code. Students open the address, check the connection, enter the code and optionally choose **Full screen**.
3. Watch the counter. **Close admission** prevents new joins. Admission also closes after five minutes, at 30 viewers, or after 60 failed attempts. Five incorrect entries block that source IP for this invitation. **Reopen with a new code** resets the invitation when a seat is available.
4. **Pause** stops capture and clears the supplied viewer while keeping connections. **Resume** restarts capture. Closing admission or rotating the code leaves existing viewers connected. If you suspect an unexpected viewer, end the class and start a fresh one.
5. **Stop sharing** or close Teleport to disconnect everyone and close the local server. Minimizing Teleport keeps the lesson active. A lock, loss of the selected interface or closure of the source window ends the session when detected.

## Set up the presenting computer

Use a managed network with direct IPv4 connectivity and a stable address for the presenter. Guest Wi-Fi with client isolation will block connections. Allow TCP 39743 from the classroom subnet only. Do not forward it through a router. The server binds to the selected interface and address. It checks local peers and uses direct routing with a one-hop TTL. A bridged LAN can extend beyond a room.

Have the administrator provision the following files in `$XDG_CONFIG_HOME/vetrune/teleport/` (normally `~/.config/vetrune/teleport/`).

| File | Requirements |
| --- | --- |
| `classroom.crt` | PEM chain, server certificate first. Its IP subject alternative name must match the selected IPv4 address. Student browsers must trust the issuer. |
| `classroom.key` | Matching unencrypted PEM private key, owned by the presenter, mode `0600` or `0400`. Keep it on this machine only. |

Use the school's existing trust policy. Never ask students to bypass a certificate warning or install a certificate from a class link. Check the certificate chain, address and expiry if the page fails to open. A DHCP address change may require a replacement certificate. There is no plaintext fallback.

## What runs and when

Teleport has no login daemon. While the selector is open it refreshes the local window list and interfaces every 1.2 seconds. The preview reads one frame locally. Only **Start class** opens the HTTPS listener. An empty or paused class still checks the session and source, but stops continuous capture. Closing admission leaves the server up until the presenter ends the class.

The [host](../src/teleport/classroom.rs) encodes a changed frame once. Each viewer acknowledges one frame before receiving another. Slow viewers skip intermediate frames. The sender targets up to five frames per second and adjusts the interval for the encoded size and audience. This is pacing for slides, with no guaranteed bandwidth ceiling or video frame rate.

The [embedded viewer](../src/teleport/classroom/viewer.html) uses HTTPS and a same-origin WebSocket over TLS 1.3. The server checks the invitation before sending pixels. The shared code grants access to whoever holds it on the permitted network. It cannot identify a particular student or prevent recording. Screenshots of the presenter controls can expose the code. Avoid sensitive material inside the selected window.

## Verification

In an isolated container network, 30 concurrent Rust clients received first frames, a wrong code was rejected and connection 31 could not join. A separate Chromium session with a temporary trusted lab issuer exercised joining, full screen, pause, resume and stop. Chromium ran without its process sandbox inside a disposable test container. Normal browsers should keep their sandbox enabled. Thirty physical browsers, actual classroom Wi-Fi, battery use and latency under congestion still need field testing.

## Коротко для преподавателя

После настройки сертификата администратором откройте **Окно → Vetrune Teleport → Класс**, выберите окно, проверьте предпросмотр и нажмите **Начать урок**. Передайте ученикам ссылку и отдельно восемь цифр. Вход открыт пять минут. Когда все подключились, нажмите **Закрыть вход**. Перерыв можно сделать кнопкой **Пауза**. По окончании урока остановите показ или закройте Teleport. Сворачивание окна сохраняет показ.
