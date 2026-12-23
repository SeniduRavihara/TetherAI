#!/usr/bin/env bash
# Builds Tether and installs it for the current user. Run it again to update.
set -euo pipefail
cd "$(dirname "$0")/.."

missing=()
for tool in cargo git bwrap systemd-run xdg-dbus-proxy; do
  command -v "$tool" >/dev/null || missing+=("$tool")
done
if ((${#missing[@]})); then
  echo "Install these first: ${missing[*]}" >&2
  exit 1
fi

cargo build --release -p tetherd -p tether-ui

data="${XDG_DATA_HOME:-$HOME/.local/share}"
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
config="$HOME/.config/tether/config.toml"
install -Dm755 -t "$HOME/.local/bin" target/release/tetherd target/release/tether-ui
install -Dm644 crates/tether-ui/ui/icon.svg "$data/icons/hicolor/scalable/apps/tether.svg"
install -Dm644 -t "$data/applications" packaging/tether.desktop
install -Dm644 -t "$units" packaging/tetherd.service
systemctl --user daemon-reload

if [[ ! -e "$config" ]]; then
  install -Dm600 packaging/config.example.toml "$config"
  echo "Edit $config, then run: systemctl --user enable --now tetherd"
  exit
fi
systemctl --user enable tetherd
systemctl --user restart tetherd
echo "Tether is running. Open it from your applications, or run: tetherd status"
