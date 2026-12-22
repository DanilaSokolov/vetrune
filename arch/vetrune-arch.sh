#!/bin/sh
# Arch Linux profile for Vetrune Desktop.
#
# This wrapper deliberately delegates the actual session to ../linux-native.sh.
# It does not install packages, edit system files, or start Docker.
set -eu

ARCH_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
PROJECT_DIR=$(CDPATH= cd -- "$ARCH_DIR/.." && pwd -P)
NATIVE_SCRIPT=$PROJECT_DIR/linux-native.sh

MODE=native
CHECK_ONLY=0
ADAPTERS=0
GPU=${VETRUNE_GPU:-}
HARDWARE=${VETRUNE_HARDWARE:-1}

usage() {
    cat <<'EOF'
Использование: vetrune-arch.sh [--native|--tty|--drm] [--gpu auto|AMD|NVIDIA|Intel]
                           [--software|--check|--adapters]

  --native      нативное окно в текущем X11/Wayland-сеансе (по умолчанию)
  --tty         полноэкранная сессия из физической Linux VT через Cage/KMS
  --drm         нативная сессия на физической VT через DRM/KMS и Vulkan
  --gpu NAME    выбрать AMD, NVIDIA или Intel; auto выбирает лучший адаптер wgpu
  --software    разрешить программный Vulkan (llvmpipe/lavapipe), только диагностика
  --check       проверить Arch, архитектуру, команды и установленные пакеты
  --adapters    вывести Vulkan-адаптеры через собранный vetrune-viewer
  --help        показать эту справку
EOF
}

die() {
    echo "vetrune-arch: $*" >&2
    exit 1
}

warn() {
    echo "vetrune-arch: предупреждение: $*" >&2
}

need_command() {
    if ! command -v "$1" >/dev/null 2>&1; then
        MISSING=$((MISSING + 1))
        echo "  отсутствует команда: $1" >&2
    fi
}

package_installed() {
    command -v pacman >/dev/null 2>&1 && pacman -Q "$1" >/dev/null 2>&1
}

check_package() {
    package=$1
    if command -v pacman >/dev/null 2>&1; then
        if package_installed "$package"; then
            echo "  пакет установлен: $package"
        else
            MISSING_PACKAGES=$((MISSING_PACKAGES + 1))
            echo "  пакет отсутствует: $package" >&2
        fi
    else
        warn "pacman не найден; проверка пакетов пропущена"
    fi
}

check_arch() {
    [ "$(uname -s)" = Linux ] || die "нужен Linux; текущая ОС: $(uname -s)"
    [ -r /etc/os-release ] || die "не найден /etc/os-release; невозможно подтвердить Arch Linux"
    # /etc/os-release is the standard, administrator-controlled OS identity file.
    # shellcheck disable=SC1091
    . /etc/os-release
    case "${ID:-}" in
        arch|archarm) ;;
        *)
            case " ${ID_LIKE:-} " in
                *" arch "*) ;;
                *) die "профиль предназначен для Arch Linux (ID=${ID:-unknown})" ;;
            esac
            ;;
    esac
    case "$(uname -m)" in
        x86_64|aarch64|armv7l) ;;
        *) die "неподдерживаемая архитектура Arch: $(uname -m)" ;;
    esac
    [ "$(id -u)" -ne 0 ] || die "не запускайте DE от root; используйте обычного пользователя"
    [ -x "$NATIVE_SCRIPT" ] || die "не найден исполняемый стек: $NATIVE_SCRIPT"
}

check_commands() {
    MISSING=0
    need_command dbus-run-session
    need_command setsid
    if [ "$MODE" != drm ]; then
        need_command timeout
        need_command xdotool
        need_command Xvfb
        need_command xauth
        need_command od
        need_command tr
        need_command seq
    fi
    if [ -n "${VETRUNE_BIN_DIR:-}" ]; then
        case "$VETRUNE_BIN_DIR" in
            /*) ;;
            *) die "VETRUNE_BIN_DIR должен быть абсолютным путём" ;;
        esac
        binaries="desktop vetrune-compositor"
        [ "$MODE" = drm ] || binaries="$binaries vetrune-viewer"
        for binary in $binaries; do
            [ -x "$VETRUNE_BIN_DIR/$binary" ] || {
                echo "  отсутствует исполняемый файл: $VETRUNE_BIN_DIR/$binary" >&2
                MISSING=$((MISSING + 1))
            }
        done
    else
        need_command cargo
        need_command rustc
    fi
    if [ "$MODE" = tty ]; then
        need_command cage
    fi
    [ "$MISSING" -eq 0 ] || die "не хватает обязательных команд или бинарников (см. список выше)"
}

check_gpu_packages() {
    MISSING_PACKAGES=0
    PACMAN_WARNED=0
    # Vulkan loader is common. The vendor package is selected explicitly below.
    check_package vulkan-icd-loader
    if [ "$MODE" = drm ]; then
        check_package libdrm
        check_package libinput
        check_package seatd
        check_package xkeyboard-config
    fi
    case "$GPU" in
        AMD) check_package mesa; check_package vulkan-radeon ;;
        Intel) check_package mesa; check_package vulkan-intel ;;
        NVIDIA)
            # nvidia-utils is valid for the proprietary driver; vulkan-nouveau is
            # the official Mesa/NVK alternative. Either one is sufficient.
            if command -v pacman >/dev/null 2>&1; then
                if package_installed nvidia-utils || package_installed vulkan-nouveau; then
                    echo "  пакет NVIDIA Vulkan установлен: nvidia-utils или vulkan-nouveau"
                else
                    MISSING_PACKAGES=$((MISSING_PACKAGES + 1))
                    echo "  отсутствует NVIDIA Vulkan: установите nvidia-utils или vulkan-nouveau" >&2
                fi
            else
                check_package nvidia-utils
            fi
            ;;
        '')
            # Auto mode cannot know which vendor will be selected until wgpu runs.
            warn "GPU не задан; wgpu выберет лучший доступный аппаратный адаптер"
            ;;
        *) die "внутренняя ошибка: неизвестный GPU '$GPU'" ;;
    esac
    if [ "$MISSING_PACKAGES" -ne 0 ]; then
        warn "драйверные пакеты не готовы; установите их через pacman (профиль ничего не устанавливает)"
    fi
}

check_display() {
    if [ "$MODE" = native ]; then
        if [ -z "${WAYLAND_DISPLAY:-}" ] && [ -z "${DISPLAY:-}" ]; then
            die "для --native нужен X11 DISPLAY или WAYLAND_DISPLAY; из VT используйте --tty"
        fi
    elif [ "$MODE" = tty ]; then
        [ -z "${WAYLAND_DISPLAY:-}" ] && [ -z "${DISPLAY:-}" ] || die "--tty запускается только из физической Linux VT"
        [ -n "${XDG_RUNTIME_DIR:-}" ] || warn "XDG_RUNTIME_DIR не задан; Cage/KMS может отказать"
    else
        [ -z "${WAYLAND_DISPLAY:-}" ] && [ -z "${DISPLAY:-}" ] || die "--drm запускается только из физической Linux VT"
        [ "$(id -u)" -ne 0 ] || die "--drm запускается от пользователя VT, не от root"
        [ -n "${XDG_RUNTIME_DIR:-}" ] || warn "XDG_RUNTIME_DIR не задан; libseat может отказать"
    fi
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --native) MODE=native ;;
        --tty) MODE=tty ;;
        --drm) MODE=drm ;;
        --gpu)
            [ "$#" -ge 2 ] || die "после --gpu нужно указать auto, AMD, NVIDIA или Intel"
            GPU=$2
            shift
            ;;
        --software)
            HARDWARE=0
            ;;
        --check)
            CHECK_ONLY=1
            ;;
        --adapters)
            ADAPTERS=1
            ;;
        --help|-h)
            usage
            exit 0
            ;;
        *)
            usage >&2
            die "неизвестный аргумент: $1"
            ;;
    esac
    shift
done

case "$GPU" in
    ''|auto|AUTO|Auto) GPU='' ;;
    AMD|amd|Amd) GPU=AMD ;;
    NVIDIA|nvidia|Nvidia) GPU=NVIDIA ;;
    Intel|intel|INTEL) GPU=Intel ;;
    *) die "неподдерживаемый GPU '$GPU'; выберите auto, AMD, NVIDIA или Intel" ;;
esac
case "$HARDWARE" in
    0|1) ;;
    *) die "VETRUNE_HARDWARE должен быть 0 или 1" ;;
esac
if [ "$MODE" = drm ] && [ "$HARDWARE" != 1 ]; then
    die "--drm требует аппаратный Vulkan; уберите --software"
fi

check_arch
check_commands
check_gpu_packages

if [ "$CHECK_ONLY" -eq 1 ] && [ "$MISSING_PACKAGES" -ne 0 ]; then
    die "проверка пакетов не пройдена; установите указанные Vulkan-пакеты и повторите --check"
fi

if [ "$CHECK_ONLY" -eq 1 ]; then
    if [ "$MODE" = native ]; then
        if [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${DISPLAY:-}" ]; then
            echo "Ок: найден графический сеанс для --native"
        else
            echo "Инфо: графический сеанс не найден; для VT используйте --tty"
        fi
    fi
    if [ "$MODE" = tty ]; then
        if [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${DISPLAY:-}" ]; then
            warn "сейчас найден графический сеанс; реальный --tty запускайте из VT"
        else
            echo "Ок: переменные графического сеанса не заданы для --tty"
        fi
    fi
    if [ "$MODE" = drm ]; then
        if [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${DISPLAY:-}" ]; then
            warn "сейчас найден графический сеанс; реальный --drm запускайте из VT"
        else
            echo "Ок: переменные графического сеанса не заданы для --drm"
        fi
    fi
    command -v vulkaninfo >/dev/null 2>&1 || warn "vulkaninfo не найден; диагностика адаптеров будет ограничена"
    echo "Проверка Arch-профиля завершена"
    exit 0
fi

if [ "$ADAPTERS" -eq 1 ]; then
    [ -z "${VETRUNE_BIN_DIR:-}" ] || [ -x "$VETRUNE_BIN_DIR/vetrune-viewer" ] || die "нет vetrune-viewer в VETRUNE_BIN_DIR"
    if [ -n "${VETRUNE_BIN_DIR:-}" ]; then
        exec "$VETRUNE_BIN_DIR/vetrune-viewer" --adapters
    fi
    exec cargo run --release --locked --manifest-path "$PROJECT_DIR/viewer/Cargo.toml" -- --adapters
fi

check_display

if [ -n "$GPU" ]; then
    export VETRUNE_GPU=$GPU
else
    unset VETRUNE_GPU
fi
export VETRUNE_HARDWARE=$HARDWARE
if [ "$MODE" = tty ]; then
    exec "$NATIVE_SCRIPT" --tty
fi
if [ "$MODE" = drm ]; then
    export VETRUNE_HARDWARE=1
    exec "$NATIVE_SCRIPT" --drm
fi
exec "$NATIVE_SCRIPT"
