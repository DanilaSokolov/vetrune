# Vetrune Teleport

[![The second screen follows a UI Gallery tab change](screenshots/teleport.png)](../README.md#try-vetrune-teleport)

Teleport runs on demand. Opening the window list queries the compositor and local interfaces. **Receive** listens for invitations. Selecting a window for one peer starts a two-minute invitation. Video starts after both peers confirm. Stop sharing to disconnect, or close Teleport to exit its process. Minimizing the window keeps the session running.

For a class using browsers, see [Classroom setup and controls](teleport-classroom.md). The following instructions describe the paired Vetrune mode.

## Try it with two computers

Use the current source build on both computers. In a Vetrune Wayland session, open **Window → Vetrune Teleport** or run the session's `desktop --teleport`. A desktop from another checkout may fail the compositor’s executable check.

1. Open UI Gallery on the first computer. In Teleport choose **Share a window**, select Gallery and check the preview. If several networks are available, choose the interface connected to the viewer.
2. On the other computer choose **Receive** and select the presenter's hostname. The invitation expires after two minutes.
3. Compare the six digits on the two devices in person. Both users must confirm within 75 seconds. Cancel if the codes differ or the request was unexpected.
4. Switch tabs in Gallery or cover Gallery with Notes. Only Gallery should appear on the viewer. Use **Full screen** on the viewer and press Escape or click to leave full screen.
5. Click **Stop sharing**, close the source window or disconnect the viewer. Start a new invitation to reconnect.

## Network and privacy

- The first version supports one directly connected IPv4 subnet on Ethernet or Wi-Fi. Clients must be able to reach each other. Guest Wi-Fi, VLAN boundaries, filtered broadcasts and client isolation can prevent discovery. No internet connection, DNS, relay or account is required.
- The sender advertises a hostname, port and ephemeral key fingerprint over UDP 39741 using multicast and subnet broadcast. The window list, titles and preview stay local. Discovery is unauthenticated. The name is a hint, never proof of identity.
- The viewer connects to TCP 39742 on the sender. Check local firewall rules on the trusted network only. Do not forward these ports on the router. The sockets are bound to the chosen interface and IP with a one-hop TTL and direct routing. Both peers recheck the interface and subnet. A bridged network can span buildings or tunnels. Physical proximity cannot be proven from an IP address.
- Each invitation uses a new Ed25519 key and TLS 1.3 with a pinned raw public key. Both computers derive the comparison code independently from the TLS exporter. Only a matching confirmation on both sides should be accepted. No persistent pairing or unattended access.
- The viewer receives a sequence of JPEG frames, without sound, input or clipboard access. The computer running the app must stay awake. A viewer can record the pixels they receive. Everything drawn inside the shared surface, including in-app messages or passwords, is visible. Close sensitive content first.

## Implementation and verification

The capture worker prepares one frame at a time. While it waits for the compositor or JPEG encoder, the sender transmits an empty frame every 600 ms and checks for an acknowledgement. This uses the existing unchanged-frame format. The network timeout stays at three seconds. A slow frame has a separate budget of twelve seconds, including up to eight seconds for compositor readback. The sender rechecks the session lock generation and network before sending any pixels.

We reproduced a disconnect when raising Teleport over Gallery on two Debian 13 ARM64 QEMU guests using llvmpipe. With the fix, the same connection survived changes of focus, Gallery tab switches and full-screen viewing. Disabling the viewer’s network interface ended the session and cleared the picture.

[Discovery](../src/teleport/lan.rs), [TLS](../src/teleport/tls.rs), [session](../src/teleport/session.rs), [UI](../src/teleport.rs) and [compositor capture](../compositor/src/export.rs) are separate. The compositor accepts Teleport requests only from the same user and the matching desktop executable. It reads the selected Wayland toplevel and its subsurfaces, excluding separate popups, the desktop, Dock and other windows. It composites transparency against a neutral background in the sending app. Unchanged revisions skip pixel readback. The viewer keeps only the latest decoded image. Capture is capped at 16 million pixels and 8192 pixels per axis, with up to about 12 frames per second. This is intended for documents and presentations.

The README animation contains four actual receiver captures from two nested Linux sessions on an isolated Docker network. The checks covered discovery without internet, matching codes, tab changes, overlapping windows, closing the source and locking the presenter. This does not establish real-world latency, power consumption or compatibility with hardware scanout. Physical Wi-Fi, restrictive firewalls, multi-GPU DRM, suspend and high-resolution performance need hardware testing.

## Что уже работает и что дальше

В «Окно → Vetrune Teleport» можно показать одно окно Wayland второму компьютеру с Vetrune. Оба устройства должны видеть друг друга в одной сети IPv4. Проверьте UDP 39741 у зрителя и TCP 39742 у отправителя. Сравните коды на обоих экранах лично. Не открывайте порты в интернет. Показ прерывается при блокировке или потере исходного окна. Чтобы выйти из полноэкранного просмотра, нажмите Esc или щёлкните мышью.

Приложение и вычисления остаются на исходном компьютере. Перенос с возможностью управления, возврат скрытого окна, браузерный клиент, XWayland, звук, аппаратное кодирование и IPv6 остаются в [планах](../TODO.md). Ввод предстоит ограничить конкретным окном с отдельным согласием и отзывом доступа. Для работы на другом процессоре понадобится отдельный удалённый запуск, например через SSH в изолированной сессии.
