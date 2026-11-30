#!/usr/bin/env bash
# Build Plume, install it for the current Linux user, refresh its shortcuts, then build the
# Windows exe, portable zip and installer.
#
#   ./build-and-install.sh              Linux build + install, then Windows build
#   ./build-and-install.sh --linux      Linux only
#   ./build-and-install.sh --windows    Windows only
#
# Both carry the browser client (./build-web.sh, run first). When its tools are missing the
# script says so and goes on: that Plume then offers the whole-window mirror only.
#
# Windows needs: rustup target x86_64-pc-windows-msvc, cargo-xwin, wine, and Inno Setup
# installed in $INNO_WINEPREFIX (default ~/.local/share/plume-build/wineprefix). The script
# says how to set up whatever is missing and never installs anything into wine by itself.
#
# Nothing here deletes files: every output is written over in place.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

do_linux=1
do_windows=1
case "${1:-}" in
  "") ;;
  --linux) do_windows=0 ;;
  --windows) do_linux=0 ;;
  -h|--help) sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
  *) echo "unknown option: $1 (try --help)" >&2; exit 2 ;;
esac

VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
step() { printf '\n\033[1;35m==> %s\033[0m\n' "$*"; }
warn() { printf '\033[1;33mwarning:\033[0m %s\n' "$*" >&2; }

# --------------------------------------------------------------------------- Browser client
# The desktop app serves it (Settings › Web), so it is built first and both builds below embed it.
if ! ./build-web.sh; then
  if [[ -f web-dist/plume.js && -f web-dist/plume_bg.wasm.gz ]]; then
    warn "the browser client didn't build: this Plume carries the one built before"
  else
    warn "the browser client didn't build: this Plume will offer the whole-window mirror only (Settings › Web)"
  fi
fi

# --------------------------------------------------------------------------- Linux
if (( do_linux )); then
  BIN_DIR="$HOME/.local/bin"
  APPS_DIR="$HOME/.local/share/applications"
  ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
  DESKTOP_DIR="$(xdg-user-dir DESKTOP 2>/dev/null || echo "$HOME/Desktop")"

  step "Linux: cargo build --release (v$VERSION)"
  cargo build --release

  step "Linux: installing to $BIN_DIR/plume"
  install -Dm755 target/release/plume "$BIN_DIR/plume"
  install -Dm644 packaging/plume.svg "$ICON_DIR/plume.svg"

  step "Linux: writing shortcuts"
  entry="[Desktop Entry]
Type=Application
Name=Plume
Comment=A design canvas that lands in code
Exec=$BIN_DIR/plume %f
Icon=plume
Terminal=false
Categories=Graphics;
StartupWMClass=Plume"
  mkdir -p "$APPS_DIR"
  printf '%s\n' "$entry" > "$APPS_DIR/plume.desktop"
  echo "  menu:    $APPS_DIR/plume.desktop"
  if [[ -d "$DESKTOP_DIR" ]]; then
    printf '%s\n' "$entry" > "$DESKTOP_DIR/plume.desktop"
    chmod +x "$DESKTOP_DIR/plume.desktop"
    echo "  desktop: $DESKTOP_DIR/plume.desktop"
  fi
  command -v update-desktop-database >/dev/null && update-desktop-database "$APPS_DIR" 2>/dev/null || true
  command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true

  "$BIN_DIR/plume" --help >/dev/null && echo "  ok: $BIN_DIR/plume runs"
fi

# --------------------------------------------------------------------------- Windows
if (( do_windows )); then
  TARGET=x86_64-pc-windows-msvc
  EXE="target/$TARGET/release/plume.exe"
  NAME="plume-$VERSION-windows-x64"
  INNO_WINEPREFIX="${INNO_WINEPREFIX:-$HOME/.local/share/plume-build/wineprefix}"
  ISCC="$INNO_WINEPREFIX/drive_c/InnoSetup/ISCC.exe"

  if ! rustup target list --installed | grep -qx "$TARGET"; then
    echo "missing Rust target. Run: rustup target add $TARGET" >&2; exit 1
  fi
  if ! command -v cargo-xwin >/dev/null; then
    echo "missing cargo-xwin. Run: cargo install --locked cargo-xwin" >&2; exit 1
  fi

  step "Windows: cargo xwin build --release --target $TARGET"
  cargo xwin build --release --target "$TARGET"

  step "Windows: portable zip"
  mkdir -p "dist/$NAME"
  cp "$EXE" packaging/windows/plume.ico "dist/$NAME/"
  (cd dist && bsdtar -a -cf "$NAME.zip" "$NAME")
  echo "  dist/$NAME.zip"

  step "Windows: installer (Inno Setup under wine)"
  if [[ ! -f "$ISCC" ]]; then
    warn "Inno Setup not found at $ISCC — skipped the installer."
    cat >&2 <<EOF
  To set it up once, download the installer from https://jrsoftware.org/isdl.php and run:
    WINEPREFIX="$INNO_WINEPREFIX" wine innosetup-<version>.exe /VERYSILENT /CURRENTUSER /DIR='C:\\InnoSetup'
  Or point INNO_WINEPREFIX at a wine prefix that already has it in C:\\InnoSetup.
EOF
  else
    # Compiling with ISCC installs nothing, so it leaves your desktop and menu alone.
    # Never run the generated setup.exe in this prefix: wine links the prefix's Desktop to
    # your real one and would overwrite the Linux shortcut written above.
    # wine is chatty on both streams; keep its output in a log and show it only on failure.
    log="dist/iscc.log"
    if WINEPREFIX="$INNO_WINEPREFIX" WINEDEBUG=-all \
      wine 'C:\InnoSetup\ISCC.exe' /Q "/DAppVersion=$VERSION" \
      "$(WINEPREFIX="$INNO_WINEPREFIX" winepath -w "$ROOT/packaging/windows/plume.iss" 2>/dev/null)" \
      > "$log" 2>&1; then
      echo "  dist/$NAME-setup.exe"
    else
      grep -v -E 'MESA|pci id|fixme:' "$log" >&2
      echo "ISCC failed; full output in $log" >&2
      exit 1
    fi
  fi
fi

step "done"
