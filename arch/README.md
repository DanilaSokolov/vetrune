# Vetrune Desktop на Arch Linux

## Что изменилось в исходниках после 0.4.0

При входе в установленный сеанс Vetrune использует пользовательскую шину D-Bus и запускает `vetrune-session.target`. [Описание сеанса, порталов и показателей GPU](../docs/platform.md#login-and-activation) содержит команды для диагностики.

При обновлении пакетов pacman записывает отметки в `/run/vetrune`. Магазин сбрасывает устаревшие данные и предупреждает о необходимости повторного входа после обновления Vetrune. Корневой хук не запускает приложение от имени пользователя. Фоновую проверку и уведомления можно отключить в магазине.

Для проверки известных уязвимостей доступен [arch-audit](https://man.archlinux.org/man/arch-audit.1.en). [Reflector](https://man.archlinux.org/man/reflector.1.en) проверяет пять свежих HTTPS-зеркал без записи в системный список. Если Reflector отсутствует или не вернул список, Магазин скачивает `core.db` с доступных HTTPS-зеркал из конфигурации pacman и показывает скорость каждого из них (до пяти серверов). [Paccache](https://man.archlinux.org/man/paccache.8.en) после подтверждения через Polkit сохраняет три последние версии каждого пакета в кэше.

```sh
sudo pacman -Syu --needed arch-audit reflector
```

Для VPN используются сохранённые профили NetworkManager. Для OpenVPN нужен `networkmanager-openvpn`. Управление Bluetooth работает через BlueZ. Vetrune опрашивает UPower и оставляет действие при закрытии крышки за logind. При активном auto-cpufreq или TLP без запущенного tlp-pd меняется только ограничение кадров Vetrune.

[Локальная сборка бинарного пакета и подписанный репозиторий](REPOSITORY.md) используют опубликованную версию 0.4.0. Изменения выше доступны при сборке из текущих исходников.

## Установка готового пакета

Скачайте пакет для x86_64 и откройте терминал в каталоге с ним. Установите Vetrune и проверьте зависимости.

```sh
sudo pacman -U ./vetrune-desktop-0.8.1-1-x86_64.pkg.tar.zst
vetrune-desktop --check
```

Для первого знакомства запустите `vetrune-desktop --native` в терминале текущего сеанса X11 или Wayland. Vetrune откроется в отдельном окне.

Для самостоятельного сеанса перейдите в свободную текстовую консоль, например **Ctrl+Alt+F3**, и войдите под обычным пользователем. Запускайте Vetrune без `sudo`.

- `vetrune-desktop --drm` использует прямой вывод DRM/KMS и требует аппаратной поддержки Vulkan.
- `vetrune-desktop --tty` запускает полноэкранный сеанс через Cage. Для диагностики с программным Vulkan доступен `vetrune-desktop --tty --software`.

Пакет Arch версии 0.8.1-1 добавляет сеанс Vetrune в меню входа GDM или SDDM. Автоматическую настройку greetd выполняет установщик Arch из Live-образа.

Пакет не заменяет существующий display manager, не создаёт `/etc/greetd/config.toml`
и не включает службы systemd. Если на чистом Arch ещё нет GDM или SDDM, установите
и настройте greetd отдельно:

```sh
sudo pacman -S --needed greetd
sudoedit /etc/greetd/config.toml
```

Сохраните прежнюю конфигурацию. Для свободного первого виртуального терминала и существующей учётной записи `greeter` используйте следующие параметры.

```toml
[terminal]
vt = 1

[default_session]
command = "/usr/lib/vetrune/greeter"
user = "greeter"
```

Проверьте наличие служебного пользователя командой `id greeter`. Включите greetd для следующей загрузки командой `sudo systemctl enable greetd.service` только при отсутствии другого менеджера входа. Если GDM или SDDM уже управляет входом, выберите **Vetrune Desktop** в
меню сеансов. Запускайте `vetrune-desktop --native` для безопасной проверки в
текущем графическом сеансе до смены display manager.

Для [входа по отпечатку](../README.ru.md#отпечатки-пальцев) на уже установленной системе добавьте `fprintd` и `polkit`, затем заново войдите в сеанс. Пакет Vetrune сам не меняет `/etc/pam.d/greetd`. Включение и отключение доступны в «Настройки → Отпечаток пальца» с подтверждением через polkit.

Этот каталог содержит два разных сценария. `vetrune-arch.sh` — профиль для
запуска Vetrune Desktop на уже установленном Arch Linux и реальном GPU. Он не
меняет `/etc`, systemd или загрузчик и не запускает Docker. Профиль проверяет
окружение и передаёт управление существующему `../linux-native.sh`, поэтому код
композитора, Xvfb, relay и native `wgpu` viewer не дублируется.

Графический установщик находится в подкаталоге [arch/live](live/README.md).
Он собирает Arch Live ISO и при подтверждении стирает выбранный отдельный пустой
внутренний диск. Это самостоятельный путь, не продолжение запуска `vetrune-arch.sh`.

## Запуск из исходников

Из каталога `outputs/desktop` этого checkout:

```sh
./arch/vetrune-arch.sh --check
./arch/vetrune-arch.sh --native
```

`--native` открывает окно в уже работающем X11 или Wayland-сеансе. Запускайте
от обычного пользователя, не через `sudo`. При первом запуске существующий
скрипт собирает три Rust-бинарника (`desktop`, `vetrune-compositor`,
`vetrune-viewer`) в `target/`.

Из физической Linux VT (например, `Ctrl+Alt+F3`), без `DISPLAY` и
`WAYLAND_DISPLAY`:

```sh
./arch/vetrune-arch.sh --drm --check
./arch/vetrune-arch.sh --drm
```

Режим `--drm` запускает собственный композитор на подключённых выходах KMS с аппаратным Vulkan. Клавиатура, указатель и переключение VT работают через libinput и libseat. При отсутствии доступного DRM/Vulkan окружение входа автоматически переходит к Cage/KMS и программному пути, поэтому ISO можно запускать в QEMU. [Выбор карты, мониторов и вывод через Vulkan](../GPU.md#прямой-вывод-drmkms). Проверка `--check` проверяет пакеты и команды без захвата экрана. Опция `--software` несовместима с `--drm`.

Для прежнего режима выполните следующую команду.

```sh
./arch/vetrune-arch.sh --tty
```

Этот режим делегируется `linux-native.sh --tty`, который запускает внутреннюю
сессию через Cage/KMS. Должны быть доступны DRM/KMS, права текущего пользователя
на графическое устройство и рабочий systemd-logind/сеанс. Это не «запуск из
SSH» и не способ обойти права доступа к `/dev/dri`.

## GPU и Vulkan

Выбор передаётся без преобразований в фильтр `VETRUNE_GPU` native viewer:

```sh
./arch/vetrune-arch.sh --gpu AMD
./arch/vetrune-arch.sh --gpu NVIDIA
./arch/vetrune-arch.sh --gpu Intel
./arch/vetrune-arch.sh --gpu auto
./arch/vetrune-arch.sh --adapters
```

В оконном режиме `auto` оставляет выбор wgpu, дискретный адаптер имеет приоритет над
интегрированным. `--software` выставляет `VETRUNE_HARDWARE=0` для диагностики
llvmpipe/lavapipe; это не ускоренный режим реального железа. Драйвер должен
поддерживать Vulkan и выбранный адаптер должен уметь выводить поверхность
текущего окна.

## Пакеты Arch

Профиль только проверяет пакеты через `pacman -Q`; автоматической установки нет.
Сначала обновите систему обычным способом, затем установите базовый toolchain и
команды, которые вызывает существующий native-скрипт:

```sh
sudo pacman -Syu
sudo pacman -S --needed base-devel rust xorg-server-xvfb xorg-xauth \
  xdotool util-linux coreutils libxkbcommon libxkbcommon-x11 wayland libx11 mesa \
  vulkan-icd-loader vulkan-tools cage dbus sudo libdrm libinput seatd xkeyboard-config
```

Для Vulkan-драйвера выбирайте пакет по фактическому GPU:

```sh
# AMD
sudo pacman -S --needed mesa vulkan-radeon

# Intel
sudo pacman -S --needed mesa vulkan-intel

# NVIDIA: один из официальных Vulkan-путей, плюс соответствующий kernel driver
sudo pacman -S --needed nvidia-utils
# или Mesa/NVK:
sudo pacman -S --needed vulkan-nouveau
```

`nvidia-utils` не заменяет kernel driver: для новых карт обычно нужен `nvidia-open`,
а для поддерживаемых старых веток — соответствующий пакет NVIDIA из Arch. Не
подбирайте драйвер только по названию в этом README; сначала проверьте модель:

```sh
lspci -k -d ::03xx
vulkaninfo --summary
```

`base-devel` и `rust` нужны для сборки checkout. `xorg-server-xvfb`,
`xorg-xauth`, `xdotool`, `util-linux` (`setsid`), `coreutils` (`timeout`, `od`,
`tr`, `seq`), `cage` и `dbus` нужны для существующего native/VT-конвейера.
`libxkbcommon`, `libxkbcommon-x11`, `wayland` и `libx11` дают системные Wayland/X11-зависимости
окна; `mesa` содержит EGL/GLES-пользовательский стек и программный fallback.
Встроенный текстовый редактор входит в DE. Для установки из магазина нужны `sudo` и разрешение на запуск pacman.
`vulkan-tools` нужен только для диагностики (`vulkaninfo`), но рекомендуется.

## Локальный пакет makepkg

`PKGBUILD` рассчитан на локальный checkout и использует исходники из соседних каталогов. Выполните команды из корня проекта.

```sh
cd arch
makepkg --printsrcinfo
makepkg -s
sudo pacman -U ./vetrune-desktop-0.8.1-1-$(uname -m).pkg.tar.zst
```

Во время `prepare()` checkout берётся из `$startdir/..`, а в `arch/src/`
попадает только нужный набор Cargo-файлов, исходников трёх crate, `shared`, `share`, `locales`,
`linux-native.sh`, `themes/Iris/theme.json` и двух Arch-
обвязок. `local-fonts/`, `target/` и частные темы не копируются. Пакет содержит
оболочку, композитор, просмотрщик, сценарии запуска, тему Iris, помощники
`lock-auth` и `fingerprint-login` и профили PAM для блокировки экрана.
Отдельный экран входа и службы systemd устанавливаются только через Live-установщик.

После установки запуск выполняется без Docker:

```sh
vetrune-desktop --check
vetrune-desktop --native --gpu AMD
vetrune-desktop --tty
vetrune-desktop --drm
```

`/usr/bin/vetrune-desktop` передаёт управление установленному профилю с
`VETRUNE_BIN_DIR=/usr/lib/vetrune/bin` и `VETRUNE_THEME_DIR=/usr/lib/vetrune/themes`.
Для сборки нужны `base-devel` и `rust`; `curl` оставлен как необязательная
зависимость для сценариев, где пользователь добавляет внешний источник/AUR,
но PKGBUILD ничего из AUR сам не загружает.

## Собранные бинарники и staging

Если Rust-сборка уже выполнена или бинарники собраны другим CI, можно не
пересобирать их:

```sh
VETRUNE_BIN_DIR=/absolute/path/to/bin ./arch/vetrune-arch.sh --check
VETRUNE_BIN_DIR=/absolute/path/to/bin ./arch/vetrune-arch.sh --native
```

В каталоге `bin` должны лежать исполняемые файлы `desktop`,
`vetrune-compositor`, `vetrune-viewer`. Для relocatable staging используйте
существующий `../linux/stage.sh`; он собирает именно этот стек и не устанавливает
системные файлы.

## Что проверяет профиль и ограничения

Профиль проверяет дистрибутив, архитектуру, запуск от обычного пользователя, команды, наличие исходников или бинарников и пакетов для выбранной карты. В режиме `--drm` проверяются `seatd`, `libdrm` и `libinput`. В оконном режиме и `--tty` нужны Xvfb и XTest. Для `--tty` дополнительно нужен Cage.

На реальном ПК ещё нужно проверить работу драйвера, получение доступа к активной консоли и восстановление дисплея после выхода.

## Официальные источники Arch

- [ArchWiki: Vulkan](https://wiki.archlinux.org/title/Vulkan) — `vulkan-icd-loader`, `vulkan-radeon`, `vulkan-intel`, `nvidia-utils`, `vulkan-nouveau` и `vulkan-tools`.
- [ArchWiki: NVIDIA](https://wiki.archlinux.org/title/NVIDIA) — выбор `nvidia-open`/ветки драйвера по семейству GPU.
- [ArchWiki: Graphics processing unit](https://wiki.archlinux.org/title/Graphics_processing_unit) — таблица драйверов GPU.
- [Arch packages: xorg-server-xvfb](https://archlinux.org/packages/extra/x86_64/xorg-server-xvfb/) — имя пакета виртуального X-сервера.
- [Arch package search](https://archlinux.org/packages/) — проверка актуальных имён и репозитория перед установкой.
