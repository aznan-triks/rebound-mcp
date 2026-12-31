#!/usr/bin/env sh
# Cross-platform installer for rebound-mcp on Linux (x64/arm64) and macOS (arm64/x64).
# Downloads the matching prebuilt binary from GitHub Releases, verifies SHA-256,
# installs to ~/.local/bin/rebound-mcp (override with INSTALL_DIR), creates a Linux
# desktop launcher, and prints a quick runtime/tunnel detection report.
# Language: English by default; set REBOUND_LANG=fr (or French LANG/LC_ALL) for French messages (ASCII-safe).
set -eu

REPO="${REBOUND_MCP_REPO:-aznan-triks/rebound-mcp}"
INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"
CONFIG_DIR="${CONFIG_DIR:-}"
VERSION="${VERSION:-latest}"
ALLOW_UNVERIFIED="${ALLOW_UNVERIFIED:-0}"

LOCALE_RAW="${REBOUND_LANG:-${LC_ALL:-${LC_MESSAGES:-${LANG:-en}}}}"
case "$LOCALE_RAW" in
  fr*|FR*) IS_FR=1 ;;
  *) IS_FR=0 ;;
esac

msg() {
  if [ "$IS_FR" = "1" ]; then
    printf '%s\n' "$2"
  else
    printf '%s\n' "$1"
  fi
}

need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    msg "Error: required command '$1' is not installed." "Erreur : commande requise '$1' introuvable." >&2
    exit 1
  fi
}

need_cmd curl
need_cmd tar

OS_RAW="$(uname -s)"
ARCH_RAW="$(uname -m)"

case "$OS_RAW" in
  Linux)  OS="linux" ;;
  Darwin) OS="macos" ;;
  *)
    msg \
      "Error: unsupported OS '$OS_RAW'. On Windows, download rebound-mcp-windows-x64.exe or run INSTALLER.cmd." \
      "Erreur : OS non pris en charge '$OS_RAW'. Sous Windows, telecharge rebound-mcp-windows-x64.exe ou lance INSTALLER.cmd." >&2
    exit 1
    ;;
esac

case "$ARCH_RAW" in
  x86_64|amd64)  ARCH="x64" ;;
  aarch64|arm64) ARCH="arm64" ;;
  *)
    msg "Error: unsupported architecture '$ARCH_RAW'." "Erreur : architecture non prise en charge '$ARCH_RAW'." >&2
    exit 1
    ;;
esac

ASSET="rebound-mcp-${OS}-${ARCH}.tar.gz"
if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
  BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
fi

TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t rebound-mcp)"
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

msg "Downloading ${ASSET} from ${REPO} (${VERSION})..." "Telechargement de ${ASSET} depuis ${REPO} (${VERSION})..."
if ! curl -fsSL "${BASE_URL}/${ASSET}" -o "${TMP_DIR}/${ASSET}"; then
  msg "Error: failed to download ${BASE_URL}/${ASSET}." "Erreur : echec du telechargement de ${BASE_URL}/${ASSET}." >&2
  msg "You can also build from source: cd rust && cargo build --release" "Tu peux aussi compiler depuis les sources : cd rust && cargo build --release" >&2
  exit 1
fi

msg "Verifying SHA-256 checksum..." "Verification de la somme SHA-256..."
if curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt"; then
  EXPECTED="$(awk -v f="$ASSET" '$2 == f || $2 == "*" f { print $1; exit }' "${TMP_DIR}/SHA256SUMS.txt")"
  if [ -z "$EXPECTED" ]; then
    msg "Warning: checksum entry for ${ASSET} not found in SHA256SUMS.txt." "Attention : empreinte introuvable pour ${ASSET} dans SHA256SUMS.txt." >&2
    if [ "$ALLOW_UNVERIFIED" != "1" ]; then
      msg "Re-run with ALLOW_UNVERIFIED=1 to continue at your own risk." "Relance avec ALLOW_UNVERIFIED=1 pour continuer a tes risques et perils." >&2
      exit 1
    fi
  else
    if command -v sha256sum >/dev/null 2>&1; then
      ACTUAL="$(sha256sum "${TMP_DIR}/${ASSET}" | awk '{ print $1 }')"
    elif command -v shasum >/dev/null 2>&1; then
      ACTUAL="$(shasum -a 256 "${TMP_DIR}/${ASSET}" | awk '{ print $1 }')"
    else
      ACTUAL=""
    fi
    if [ -z "$ACTUAL" ]; then
      msg "Warning: neither sha256sum nor shasum found." "Attention : ni sha256sum ni shasum trouve." >&2
      if [ "$ALLOW_UNVERIFIED" != "1" ]; then
        msg "Re-run with ALLOW_UNVERIFIED=1 to continue at your own risk." "Relance avec ALLOW_UNVERIFIED=1 pour continuer a tes risques et perils." >&2
        exit 1
      fi
    elif [ "$ACTUAL" != "$EXPECTED" ]; then
      msg "Error: SHA-256 mismatch for ${ASSET}!" "Erreur : empreinte SHA-256 invalide pour ${ASSET} !" >&2
      echo "  expected: ${EXPECTED}" >&2
      echo "  actual:   ${ACTUAL}" >&2
      exit 1
    else
      msg "SHA-256 verified (${ACTUAL})." "SHA-256 verifie (${ACTUAL})."
    fi
  fi
else
  msg "Warning: SHA256SUMS.txt unavailable." "Attention : SHA256SUMS.txt indisponible." >&2
  if [ "$ALLOW_UNVERIFIED" != "1" ]; then
    msg "Re-run with ALLOW_UNVERIFIED=1 to continue at your own risk." "Relance avec ALLOW_UNVERIFIED=1 pour continuer a tes risques et perils." >&2
    exit 1
  fi
fi

if ! mkdir -p "$INSTALL_DIR" 2>/dev/null; then
  msg "Error: cannot create install directory '${INSTALL_DIR}'." "Erreur : impossible de creer le dossier d'installation '${INSTALL_DIR}'." >&2
  exit 1
fi
PROBE_FILE="${INSTALL_DIR}/.rebound-probe-$$"
if ! : > "$PROBE_FILE" 2>/dev/null; then
  msg "Error: install directory '${INSTALL_DIR}' is not writable. Set INSTALL_DIR to a writable folder." "Erreur : le dossier d'installation '${INSTALL_DIR}' n'est pas accessible en ecriture. Definis INSTALL_DIR vers un dossier accessible." >&2
  exit 1
fi
rm -f "$PROBE_FILE"

tar -xzf "${TMP_DIR}/${ASSET}" -C "$TMP_DIR"
BIN_SRC=""
for cand in "${TMP_DIR}/rebound-mcp" "${TMP_DIR}/easy-mcp"; do
  if [ -f "$cand" ]; then
    BIN_SRC="$cand"
    break
  fi
done
if [ -z "$BIN_SRC" ]; then
  msg "Error: executable not found inside ${ASSET}." "Erreur : executable introuvable dans ${ASSET}." >&2
  exit 1
fi

if command -v install >/dev/null 2>&1; then
  install -m 755 "$BIN_SRC" "${INSTALL_DIR}/rebound-mcp"
else
  cp "$BIN_SRC" "${INSTALL_DIR}/rebound-mcp"
  chmod 755 "${INSTALL_DIR}/rebound-mcp"
fi

if [ -n "$CONFIG_DIR" ]; then
  if ! mkdir -p "$CONFIG_DIR" 2>/dev/null; then
    msg "Error: cannot create CONFIG_DIR '${CONFIG_DIR}'." "Erreur : impossible de creer CONFIG_DIR '${CONFIG_DIR}'." >&2
    exit 1
  fi
  CFG_PROBE="${CONFIG_DIR}/.rebound-probe-$$"
  if ! : > "$CFG_PROBE" 2>/dev/null; then
    msg "Error: CONFIG_DIR '${CONFIG_DIR}' is not writable." "Erreur : CONFIG_DIR '${CONFIG_DIR}' n'est pas accessible en ecriture." >&2
    exit 1
  fi
  rm -f "$CFG_PROBE"
  if [ "$OS" = "macos" ]; then
    PTR_DIR="${HOME}/Library/Application Support/rebound-mcp"
  else
    PTR_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/rebound-mcp"
  fi
  PTR_FILE="${PTR_DIR}/data-dir.txt"
  DEFAULT_CFG="${HOME}/.easy-mcp"
  # Absolute: the pointer is read later from any folder.
  CFG_CLEAN="$(CDPATH= cd -- "$CONFIG_DIR" && pwd)"
  if [ "$CFG_CLEAN" != "$DEFAULT_CFG" ]; then
    mkdir -p "$PTR_DIR"
    printf '%s\n' "$CFG_CLEAN" > "$PTR_FILE"
    msg "Configured custom config directory: ${CFG_CLEAN}" "Dossier de configuration personnalise enregistre : ${CFG_CLEAN}"
  else
    rm -f "$PTR_FILE"
  fi
fi

if [ "$OS" = "macos" ] && command -v xattr >/dev/null 2>&1; then
  xattr -d com.apple.quarantine "${INSTALL_DIR}/rebound-mcp" 2>/dev/null || true
fi

if [ "$OS" = "linux" ]; then
  APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
  mkdir -p "$APP_DIR"
  DESKTOP_ICON="utilities-terminal"
  if [ -f "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/256x256/apps/rebound-mcp.png" ]; then
    DESKTOP_ICON="rebound-mcp"
  fi
  cat > "${APP_DIR}/rebound-mcp.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=rebound-mcp
Comment=Connect local project folders to web and desktop AI clients via MCP
Exec="${INSTALL_DIR}/rebound-mcp"
Icon=${DESKTOP_ICON}
StartupWMClass=rebound-mcp
Terminal=false
Categories=Development;Utility;
EOF
fi

# Verify shared libraries on Linux (GTK3 / WebKitGTK 4.1) before claiming success
MISSING_LIBS=""
if [ "$OS" = "linux" ] && command -v ldd >/dev/null 2>&1; then
  MISSING_LIBS="$(ldd "${INSTALL_DIR}/rebound-mcp" 2>/dev/null | awk '/not found/ { print $1 }' | tr '\n' ' ' | sed 's/ *$//')"
fi

# Environment detection report (works with or without Docker)
HAS_DOCKER=0
HAS_PODMAN=0
HAS_NERDCTL=0
HAS_BWRAP=0
BWRAP_READY=0
HAS_TAILSCALE=0
command -v docker >/dev/null 2>&1 && HAS_DOCKER=1
command -v podman >/dev/null 2>&1 && HAS_PODMAN=1
command -v nerdctl >/dev/null 2>&1 && HAS_NERDCTL=1
if command -v bwrap >/dev/null 2>&1; then
  HAS_BWRAP=1
  if bwrap --ro-bind / / true >/dev/null 2>&1; then
    BWRAP_READY=1
  fi
fi
command -v tailscale >/dev/null 2>&1 && HAS_TAILSCALE=1

echo ""
msg "Installed rebound-mcp to ${INSTALL_DIR}/rebound-mcp" "rebound-mcp installe dans ${INSTALL_DIR}/rebound-mcp"
if [ -n "$MISSING_LIBS" ]; then
  echo ""
  msg \
    "  [WARN] Missing Linux runtime libraries (${MISSING_LIBS}). Install them before running rebound-mcp:" \
    "  [ATTENTION] Bibliotheques Linux manquantes (${MISSING_LIBS}). Installe-les avant de lancer rebound-mcp :"
  echo "    Debian/Ubuntu: sudo apt-get update && sudo apt-get install -y libwebkit2gtk-4.1-0 libgtk-3-0"
  echo "    Fedora:        sudo dnf install -y webkit2gtk4.1 gtk3"
  echo "    Arch:          sudo pacman -S webkit2gtk-4.1 gtk3"
fi
msg "Detected runtimes on this machine:" "Moteurs detectes sur cette machine :"
[ "$HAS_DOCKER" = "1" ]    && echo "  [OK] Docker (Docker / OrbStack / Colima)"
[ "$HAS_PODMAN" = "1" ]    && echo "  [OK] Podman"
[ "$HAS_NERDCTL" = "1" ]   && echo "  [OK] nerdctl (Rancher Desktop / Lima)"
if [ "$HAS_BWRAP" = "1" ]; then
  if [ "$BWRAP_READY" = "1" ]; then
    echo "  [OK] bubblewrap (lightweight Linux sandbox, ready)"
  else
    msg \
      "  [WARN] bubblewrap installed, but user namespaces are restricted on this host (Direct mode works without it)." \
      "  [ATTENTION] bubblewrap est installe, mais les user namespaces sont restreints sur cet hote (le mode direct fonctionne sans)."
  fi
fi
[ "$HAS_TAILSCALE" = "1" ] && echo "  [OK] Tailscale Funnel"
if [ "$HAS_DOCKER" = "0" ] && [ "$HAS_PODMAN" = "0" ] && [ "$HAS_NERDCTL" = "0" ] && [ "$HAS_BWRAP" = "0" ]; then
  msg \
    "  [INFO] No container/sandbox engine detected: Direct mode (no Docker required) works out of the box." \
    "  [INFO] Aucun moteur de conteneur detecte : le mode direct (sans Docker) fonctionne tout de suite."
  if [ "$OS" = "linux" ]; then
    msg \
      "  Tip: install bubblewrap (sudo apt install bubblewrap) or Podman for lightweight zero-Docker isolation." \
      "  Astuce : installe bubblewrap (sudo apt install bubblewrap) ou Podman pour une isolation legere sans Docker."
  fi
fi

case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    msg "Add ${INSTALL_DIR} to your PATH:" "Ajoute ${INSTALL_DIR} a ton PATH :"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
msg \
  "Run 'rebound-mcp' to open the Studio UI (with the 4-step Setup Guide), or 'rebound-mcp serve /path/to/project' for headless MCP." \
  "Lance 'rebound-mcp' pour ouvrir le Studio (avec le Guide en 4 etapes), ou 'rebound-mcp serve /chemin/projet' en ligne de commande."
