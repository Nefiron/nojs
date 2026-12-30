#!/bin/sh
# Install Nojs for the current user. `./install.sh --uninstall` removes it.
set -eu
cd "$(dirname "$0")"

bin="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
apps="$data/applications"
icons="$data/icons/hicolor"

[ ! -x "$bin/nojs" ] || "$bin/nojs" quit || true

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin/nojs" "$bin/nojs-window" "$apps/io.github.nefiron.Nojs.desktop" \
        "$icons/scalable/apps/io.github.nefiron.Nojs.svg" \
        "$icons/scalable/apps/io.github.nefiron.Nojs-paused.svg" \
        "$icons/symbolic/apps/io.github.nefiron.Nojs-symbolic.svg" \
        "$icons/symbolic/apps/io.github.nefiron.Nojs-paused-symbolic.svg" \
        "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/io.github.nefiron.Nojs.desktop"
    echo "Nojs removed."
    exit 0
fi

cargo build --release
install -Dm755 -t "$bin" target/release/nojs target/release/nojs-window
install -Dm644 -t "$icons/scalable/apps" data/icons/io.github.nefiron.Nojs.svg data/icons/io.github.nefiron.Nojs-paused.svg
install -Dm644 -t "$icons/symbolic/apps" data/icons/*-symbolic.svg
mkdir -p "$apps"
sed "s|@BIN@|$bin|" data/io.github.nefiron.Nojs.desktop > "$apps/io.github.nefiron.Nojs.desktop"
# Tell the running desktop that the icons and launcher changed.
touch "$icons"
command -v update-desktop-database >/dev/null && update-desktop-database -q "$apps" || true
echo "Installed. Open \"Nojs\" from your applications, or run: nojs"
