#!/usr/bin/env bash
# Build warframe-lite and install it for the current user: the `wf-lite`
# binary into ~/.local/bin, plus an application-menu entry and icon.
#
# Usage (from anywhere inside the repo):
#   packaging/install.sh              build (release) and install
#   packaging/install.sh --no-build   install the existing target/release/wf-lite
#   packaging/install.sh --uninstall  remove everything this script installs
#
# Overridable: BIN_DIR (default ~/.local/bin), XDG_DATA_HOME (default
# ~/.local/share). Never uses sudo — see the CAP_SYS_PTRACE note printed at
# the end (docs/mem-scan.md: deliberately not automated).
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bin_dir="${BIN_DIR:-$HOME/.local/bin}"
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
app_dir="$data_dir/applications"
icon_root="$data_dir/icons/hicolor"
png_sizes=(16 24 32 48 64 128 256)

bin="$bin_dir/wf-lite"
desktop="$app_dir/warframe-lite.desktop"
svg="$icon_root/scalable/apps/warframe-lite.svg"

say() { printf '==> %s\n' "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }

# Rebuild the icon cache (a stale one makes menus show a placeholder icon)
# and the menu database. Each tool is optional; missing ones are skipped.
refresh_menu() {
    if have gtk-update-icon-cache; then
        gtk-update-icon-cache -f -t -q "$icon_root" || true
    fi
    if have update-desktop-database; then
        update-desktop-database -q "$app_dir" || true
    fi
    if have kbuildsycoca6; then
        kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
    elif have kbuildsycoca5; then
        kbuildsycoca5 --noincremental >/dev/null 2>&1 || true
    fi
}

uninstall() {
    say "Removing warframe-lite"
    rm -fv "$bin" "$desktop" "$svg"
    for s in "${png_sizes[@]}"; do
        rm -fv "$icon_root/${s}x${s}/apps/warframe-lite.png"
    done
    refresh_menu
    say "Done. Cached data in ~/.cache/warframe-lite and config were left in place."
}

build=1
case "${1:-}" in
    "") ;;
    --no-build) build=0 ;;
    --uninstall) uninstall; exit 0 ;;
    -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1 (try --help)" >&2; exit 2 ;;
esac

if [[ $build -eq 1 ]]; then
    say "Building release binary (cargo build --release --bin wf-lite)"
    (cd "$repo" && cargo build --release --bin wf-lite)
fi
built="$repo/target/release/wf-lite"
[[ -x "$built" ]] || { echo "no built binary at $built — run without --no-build" >&2; exit 1; }

say "Installing binary -> $bin"
install -Dm755 "$built" "$bin"

# Absolute Exec path: desktop sessions (e.g. Plasma) often don't have
# ~/.local/bin on PATH, which makes a bare `Exec=wf-lite` fail to launch.
say "Installing menu entry -> $desktop"
mkdir -p "$app_dir"
sed "s|^Exec=wf-lite\$|Exec=$bin|" "$repo/packaging/warframe-lite.desktop" > "$desktop.tmp"
chmod 644 "$desktop.tmp"
mv "$desktop.tmp" "$desktop"

say "Installing icon -> $icon_root"
install -Dm644 "$repo/packaging/warframe-lite.svg" "$svg"
# PNG fallbacks for menus/panels that don't render the SVG.
if have rsvg-convert; then
    for s in "${png_sizes[@]}"; do
        mkdir -p "$icon_root/${s}x${s}/apps"
        rsvg-convert -w "$s" -h "$s" "$repo/packaging/warframe-lite.svg" \
            -o "$icon_root/${s}x${s}/apps/warframe-lite.png"
    done
else
    say "rsvg-convert not found — installed the SVG icon only"
fi

say "Refreshing icon cache and application menu"
refresh_menu

say "Installed. Launch 'warframe-lite' from your application menu, or run: $bin"
if pgrep -x wf-lite >/dev/null 2>&1; then
    say "Note: wf-lite is already running — quit and relaunch it to use the new build."
fi
cat <<EOF
==> Note: Scan Memory needs permission to read the game's memory, and a new
    binary loses any earlier grant. If you use it, re-run (see docs/mem-scan.md):
      sudo setcap cap_sys_ptrace=+ep $bin
==> If the menu still shows a blank/old icon, log out and back in (on KDE:
    systemctl --user restart plasma-plasmashell).
EOF
