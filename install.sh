#!/usr/bin/env bash
# Instalador de maple-shell.
#
# Compila el workspace, instala el binario, el servicio systemd y la config
# por defecto. Idempotente: se puede ejecutar varias veces.
#
# Uso:
#   ./install.sh            # compila e instala
#   ./install.sh --no-build # instala el binario ya compilado

set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${HOME}/.local/bin"
SERVICE_DIR="${HOME}/.config/systemd/user"
CONFIG_DIR="${HOME}/.config/maple-shell"

log() { printf '\033[1;34m[install]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[install]\033[0m %s\n' "$*"; }

# --- Dependencias -----------------------------------------------------------
check_deps() {
    local missing=()
    for cmd in hyprctl nmcli wpctl brightnessctl playerctl cliphist grim; do
        command -v "$cmd" >/dev/null 2>&1 || missing+=("$cmd")
    done
    if [ ${#missing[@]} -gt 0 ]; then
        warn "faltan dependencias: ${missing[*]}"
        warn "en Arch: sudo pacman -S hyprland networkmanager wireplumber brightnessctl playerctl cliphist grim"
    fi
}

# --- Compilación ------------------------------------------------------------
build() {
    if [ "${1:-}" = "--no-build" ]; then
        log "saltando compilación"
        return
    fi
    log "compilando en modo release"
    (cd "$REPO_DIR" && cargo build --release)
}

# --- Instalación ------------------------------------------------------------
install_bin() {
    log "instalando binario en $BIN_DIR"
    mkdir -p "$BIN_DIR"
    install -m 755 "$REPO_DIR/target/release/maple-shell" "$BIN_DIR/maple-shell"
}

install_service() {
    log "instalando servicio systemd"
    mkdir -p "$SERVICE_DIR"
    sed "s|/home/maple/.local/bin/maple-shell|$BIN_DIR/maple-shell|" \
        "$REPO_DIR/packaging/maple-shell.service" > "$SERVICE_DIR/maple-shell.service"
    systemctl --user daemon-reload
}

install_config() {
    if [ -f "$CONFIG_DIR/config.json" ]; then
        log "config existente conservada en $CONFIG_DIR/config.json"
        return
    fi
    log "creando config por defecto"
    mkdir -p "$CONFIG_DIR"
    "$BIN_DIR/maple-shell" theme >/dev/null 2>&1 || true
    "$BIN_DIR/maple-shell" import || true
}

install_transition() {
    log "instalando script de transición"
    install -m 755 "$REPO_DIR/scripts/maple-shell-transition.sh" "$BIN_DIR/maple-shell-transition"
}

# --- Main -------------------------------------------------------------------
check_deps
build "${1:-}"
install_bin
install_service
install_config
install_transition

log "listo"
echo
echo "  Arrancar:   systemctl --user start maple-shell.service"
echo "  Habilitar:  systemctl --user enable maple-shell.service"
echo "  Transición: maple-shell-transition start   (cierra quickshell)"
echo "  Ajustes:    SUPER + I"
