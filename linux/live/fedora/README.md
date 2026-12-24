# Vetrune и Fedora 44 Live

Используйте отдельную сборочную машину Fedora 44 x86_64 с доступом к сети и QEMU. Понадобятся lorax, lorax-lmc-virt, qemu-system-x86, xorriso, createrepo_c, pykickstart, rpm и curl.

```sh
sudo linux/live/fedora/build.sh "$PWD/../vetrune-desktop-0.10.0-1.x86_64.rpm" "$PWD/../iso"
```

По умолчанию скрипт получает образ запуска из Fedora Everything 44. Для локального образа передайте абсолютный путь через `sudo env VETRUNE_FEDORA_BOOT_ISO=/path/to/boot.iso ...`. Проверьте источник и контрольную сумму перед сборкой. На выходе создаются `vetrune-fedora-44-x86_64.iso` и файл SHA-256.

`mkksiso` добавляет локальный репозиторий с RPM и ярлыки. Сборочный профиль `vetrune-live.ks` предназначен исключительно для виртуального диска QEMU, созданного lorax. Он содержит автоматическую разметку. Не используйте его для установки на собственный компьютер. Временная машина должна предоставлять QEMU HARDDISK как /dev/sda.

В Live-среде `greetd` запускает собственную Vetrune Wayland session для
временного `liveuser`. Wrapper проверяет Fedora Live marker и передаёт
`VETRUNE_LIVE_INSTALL=1`, после чего Vetrune открывает native мастер. Сеть,
ядро, драйверы и дополнительные приложения выбираются в Vetrune. Мастер
открывает штатный `/usr/bin/liveinst` без автоматической разметки. Anaconda
выполняет интерактивную установку и вызывает `95-vetrune.ks` для применения
пакетов и настройки greetd в `/mnt/sysroot`.

В мастере можно отдельно включить перенос активного профиля Wi-Fi. В план записывается только UUID. Существующий профиль в целевой системе сохраняется. Если профиль нельзя перенести, подключитесь к Wi-Fi повторно после установки.

Live-only `initial_session`, wrapper и его systemd drop-in удаляются из
целевой системы; в ней остаётся только default session собственного Vetrune
greeter. Поэтому Live-автологин не становится постоянным автологином после
установки.
