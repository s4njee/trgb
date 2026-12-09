#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ] || [ "$(id -u)" = 0 ]; then
    echo "Run this on macOS as the logged-in desktop user, without sudo." >&2
    exit 1
fi

build_editor=true
case "${1-}" in
    "") ;;
    --daemon-only) build_editor=false ;;
    *) echo "Usage: sh packaging/install-macos.sh [--daemon-only]" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || exit 2

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo"

domain=gui/$(id -u)
label=io.trgb.trgbd
target=$domain/$label
start_agent=true
if ! launchctl print "$domain" >/dev/null 2>&1; then
    start_agent=false
fi

# An explicit target directory keeps Cargo config overrides from moving the binary.
build_dir="$repo/target/macos-install"
cargo build --locked --release --target-dir "$build_dir" -p trgbd
if "$build_editor"; then
    # Compile shaders on first launch. Xcode's separate Metal compiler is not
    # needed to build the app, including when the Mac is offline.
    cargo build --locked --release --target-dir "$build_dir" -p trgb-app --features gpui_platform/runtime_shaders
fi

bin_dir="$HOME/.local/bin"
agents="$HOME/Library/LaunchAgents"
logs="$HOME/Library/Logs/trgb"
daemon="$bin_dir/trgbd"
agent="$agents/$label.plist"
mkdir -p "$bin_dir" "$agents" "$logs"
staged=$(mktemp "$agents/.trgbd.XXXXXXXX")
trap 'rm -f -- "$staged"' EXIT

cp packaging/io.trgb.trgbd.plist "$staged"
plutil -insert ProgramArguments.0 -string "$daemon" "$staged"
plutil -replace StandardErrorPath -string "$logs/trgbd.log" "$staged"
plutil -lint "$staged" >/dev/null

if "$start_agent" && launchctl print "$target" >/dev/null 2>&1; then
    launchctl bootout "$target"
fi
install -m 755 "$build_dir/release/trgbd" "$daemon"
chmod 644 "$staged"
mv -f -- "$staged" "$agent"

if "$build_editor"; then
    bundle="$HOME/Applications/trgb.app/Contents"
    mkdir -p "$bundle/MacOS"
    install -m 755 "$build_dir/release/trgb" "$bundle/MacOS/trgb"
    install -m 644 packaging/trgb-macos-info.plist "$bundle/Info.plist"
fi

if "$start_agent"; then
    launchctl enable "$target"
    launchctl bootstrap "$domain" "$agent"
    launchctl print "$target" >/dev/null
    echo "Installed and loaded trgbd. Log: $logs/trgbd.log"
else
    echo "Installed trgbd. The agent loads at the next macOS desktop login."
fi
