#!/usr/bin/env bash
# Build the Jarvis .deb: both programs, the default config, the Twring scripts, the menu
# entry and a systemd --user unit (installed for every user, enabled by none).
#
#   scripts/build_deb.sh            # release build, then target/debian/jarvis-rs_<version>_<arch>.deb
#   scripts/build_deb.sh --no-build # package the programs already in target/release
#
# After installing:  systemctl --user enable --now jarvis-rs.service
# (or `jarvis install-service --enable`, which writes your own unit with your DISPLAY).
set -euo pipefail
umask 022

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ "${1:-}" != "--no-build" ]]; then
  # Thin LTO gets killed for lack of memory on small machines; this build fits.
  CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
    cargo build --release -p jarvis-core -p jarvis-desktop -j "${JOBS:-2}"
fi
for program in jarvis jarvis-desktop; do
  [[ -x "target/release/$program" ]] || { echo "target/release/$program is missing: build first"; exit 1; }
done

VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
ARCH="$(dpkg --print-architecture)"
STAGE="target/debian/jarvis-rs_${VERSION}_${ARCH}"
SHARE="$STAGE/usr/share/jarvis-rs"
rm -rf "$STAGE"
mkdir -p "$STAGE/DEBIAN" "$STAGE/usr/bin" "$SHARE/scripts" "$STAGE/usr/share/applications" \
  "$STAGE/usr/lib/systemd/user" "$STAGE/usr/share/doc/jarvis-rs"

install -m 0755 -s target/release/jarvis target/release/jarvis-desktop "$STAGE/usr/bin/"
# Only the config and its prompts: never a .env or other local files.
install -D -m 0644 config/jarvis.toml "$SHARE/config/jarvis.toml"
install -D -m 0644 -t "$SHARE/config/prompts" config/prompts/*.md
install -m 0755 scripts/twring_setup.sh "$SHARE/scripts/"
install -m 0644 scripts/twring_turn.py "$SHARE/scripts/"
install -m 0644 README.md "$STAGE/usr/share/doc/jarvis-rs/"
install -m 0644 LICENSE "$STAGE/usr/share/doc/jarvis-rs/copyright"
for size in 32 128 256; do
  mkdir -p "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps"
  install -m 0644 "jarvis-desktop/icons/${size}x${size}.png" \
    "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps/jarvis-rs.png"
done

cat > "$STAGE/usr/share/applications/jarvis-rs.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Jarvis
Comment=Personal assistant: chat, voice, memory and tools
Exec=jarvis-desktop
Icon=jarvis-rs
Terminal=false
Categories=Utility;
Keywords=assistant;AI;voice;
EOF

# The same unit `jarvis install-service` writes, for any user: %h is their home.
cat > "$STAGE/usr/lib/systemd/user/jarvis-rs.service" <<'EOF'
[Unit]
Description=Jarvis (Rust) personal assistant: dashboard, API, reminders, Telegram, calls
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=%h
ExecStart=/usr/bin/jarvis serve
Environment=PATH=%h/.local/bin:%h/.cargo/bin:/usr/local/bin:/usr/bin:/bin
Restart=on-failure
RestartSec=5
RestartPreventExitStatus=3
SuccessExitStatus=3

[Install]
WantedBy=default.target
EOF

# Library packages the programs link to, as dpkg-shlibdeps finds them.
SHLIBS="$(mktemp -d)"
trap 'rm -rf "$SHLIBS"' EXIT
mkdir -p "$SHLIBS/debian"
printf 'Source: jarvis-rs\n\nPackage: jarvis-rs\nArchitecture: any\n' > "$SHLIBS/debian/control"
DEPENDS="$(cd "$SHLIBS" && dpkg-shlibdeps -O "$ROOT/$STAGE/usr/bin/jarvis" "$ROOT/$STAGE/usr/bin/jarvis-desktop" 2>/dev/null \
  | sed -n 's/^shlibs:Depends=//p')"

SIZE="$(du -sk --exclude=DEBIAN "$STAGE" | cut -f1)"
cat > "$STAGE/DEBIAN/control" <<EOF
Package: jarvis-rs
Version: $VERSION
Architecture: $ARCH
Maintainer: Jarvis <jarvis@localhost>
Installed-Size: $SIZE
Depends: ${DEPENDS:+$DEPENDS, }bubblewrap
Recommends: xdotool, wmctrl, xclip, playerctl, pulseaudio-utils, libnotify-bin, ffmpeg, xdg-utils, tesseract-ocr, python3-gi, gir1.2-atspi-2.0
Suggests: brightnessctl, xvfb, nodejs, libreoffice-core
Section: utils
Priority: optional
Description: Jarvis personal assistant, native and in Rust
 Chat and voice assistant with memory, reminders, tools, agents and a web
 dashboard. Runs local models through Ollama or cloud providers.
 .
 Start it with jarvis-desktop, or as a background service:
 systemctl --user enable --now jarvis-rs.service
EOF

fakeroot dpkg-deb --build --root-owner-group -Zxz "$STAGE" >/dev/null
echo "$STAGE.deb"
dpkg-deb --info "$STAGE.deb" | sed -n '/Package:/,$p'
