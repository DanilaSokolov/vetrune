FROM rust:slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev
WORKDIR /src
COPY Cargo.* ./
COPY ui/Cargo.toml ui/
COPY diagnostics diagnostics
RUN mkdir src ui/src && touch ui/src/lib.rs && echo 'fn main(){}' > src/main.rs && cargo build --release --locked -j 4 && rm src/main.rs ui/src/lib.rs
COPY ui/src ui/src
COPY shared/keyboard.rs shared/display.rs shared/display_scale.rs shared/preferences.rs shared/landscape.rs shared/monitors.rs shared/
COPY locales locales
COPY src src
RUN touch src/main.rs ui/src/lib.rs && cargo build --release --locked -j 4 && strip target/release/desktop
FROM rust:slim-trixie AS vnc-build
WORKDIR /vnc
COPY docker/bridge/ ./
RUN cargo build --locked --release -j 4 && strip target/release/vetrune-vnc
# Extract the noVNC client assets without installing the old server.
FROM debian:trixie-slim AS novnc-assets
RUN apt-get update && apt-get download novnc && dpkg-deb -x novnc_*.deb /assets
FROM debian:trixie-slim
COPY --from=novnc-assets /assets/usr/share/novnc/ /usr/share/novnc/
COPY --from=vnc-build /vnc/target/release/vetrune-vnc /usr/local/bin/
RUN apt-get update && apt-get install -y --no-install-recommends xvfb x11vnc openbox xterm fonts-dejavu-core libgl1-mesa-dri libegl1 libgl1 libxkbcommon-x11-0 libxcursor1 libxi6 libxrandr2 ca-certificates && rm -rf /var/lib/apt/lists/* && useradd -m demo
RUN apt-get update && apt-get install -y --no-install-recommends wmctrl x11-utils pcmanfm dbus-x11 xdotool && rm -rf /var/lib/apt/lists/*
RUN apt-get update && apt-get install -y --no-install-recommends librsvg2-common at-spi2-core && rm -rf /var/lib/apt/lists/*
RUN apt-get update && apt-get install -y --no-install-recommends libglib2.0-bin librsvg2-bin
COPY --chmod=0440 docker/vetrune-store.sudoers /etc/sudoers.d/vetrune-store
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends sudo && visudo -c && touch /etc/vetrune-demo
RUN apt-get update && apt-get install -y --no-install-recommends xdg-desktop-portal curl cups cups-client cups-ipp-utils cups-filters sane-utils poppler-utils
COPY --from=build /src/target/release/desktop /usr/local/bin/
COPY --from=build /src/target/release/vetrune-diag /usr/local/bin/
COPY share /usr/local/share/
COPY share/xdg-desktop-portal /usr/share/xdg-desktop-portal
ENV XDG_CURRENT_DESKTOP=Vetrune
RUN for app in editor files settings terminal apps store monitor calendar notes mail print; do ln -s /usr/local/bin/desktop "/usr/local/bin/vetrune-$app" || exit 1; done
COPY start.sh /start.sh
COPY LICENSE compositor/LICENSE-Smithay.txt /usr/share/licenses/vetrune-desktop/
USER demo
ENV DISPLAY=:99 LIBGL_ALWAYS_SOFTWARE=1
CMD ["sh","/start.sh"]
