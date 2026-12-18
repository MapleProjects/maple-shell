#!/usr/bin/env bash
# Transición end4-pC (Quickshell) -> maple-shell (Rust nativo).
#
# Cierra Quickshell y arranca maple-shell. Idempotente: si maple-shell ya
# está corriendo, no hace nada.
#
# Uso:
#   maple-shell-transition.sh start    # cierra quickshell, arranca maple-shell
#   maple-shell-transition.sh stop     # detiene maple-shell
#   maple-shell-transition.sh revert   # detiene maple-shell, arranca quickshell
#   maple-shell-transition.sh status   # muestra qué está corriendo

set -euo pipefail

BIN="${MAPLE_SHELL_BIN:-$HOME/.local/bin/maple-shell}"
QS_SERVICE="quickshell-end4.service"
MAPLE_SERVICE="maple-shell.service"
RUNTIME="${XDG_RUNTIME_DIR:-/tmp}"

log() { printf '[maple-shell-transition] %s\n' "$*"; }

is_running() {
    pgrep -f "maple-shell run" >/dev/null 2>&1
}

stop_quickshell() {
    if systemctl --user is-active --quiet "$QS_SERVICE" 2>/dev/null; then
        log "deteniendo $QS_SERVICE"
        systemctl --user stop "$QS_SERVICE" || true
    fi
    # Por si quedó una instancia manual de qs.
    if pgrep -f "qs -c end4-pC" >/dev/null 2>&1; then
        log "matando instancias manuales de qs"
        pkill -f "qs -c end4-pC" || true
    fi
    # Los watchers de cliphist dependen de qs; se relanzan sin el ipc call.
    pkill -f "qs -c end4-pC ipc call" 2>/dev/null || true
}

start_maple() {
    if is_running; then
        log "maple-shell ya está corriendo"
        return 0
    fi
    if [ ! -x "$BIN" ]; then
        log "ERROR: no se encontró el binario en $BIN"
        exit 1
    fi
    log "arrancando maple-shell"
    if systemctl --user list-unit-files 2>/dev/null | grep -q "^$MAPLE_SERVICE"; then
        systemctl --user start "$MAPLE_SERVICE"
    else
        nohup "$BIN" run >"$RUNTIME/maple-shell.log" 2>&1 &
        disown || true
    fi
}

stop_maple() {
    if systemctl --user is-active --quiet "$MAPLE_SERVICE" 2>/dev/null; then
        log "deteniendo $MAPLE_SERVICE"
        systemctl --user stop "$MAPLE_SERVICE" || true
    fi
    pkill -f "maple-shell run" 2>/dev/null || true
    pkill -f "maple-shell bar" 2>/dev/null || true
    pkill -f "maple-shell notifications" 2>/dev/null || true
    pkill -f "maple-shell osd" 2>/dev/null || true
    rm -f "$RUNTIME/maple-shell/"*.pid 2>/dev/null || true
}

start_quickshell() {
    log "arrancando $QS_SERVICE"
    systemctl --user start "$QS_SERVICE" || true
}

status() {
    printf 'quickshell:  '
    if pgrep -f "qs -c end4-pC" >/dev/null 2>&1; then
        printf 'corriendo (pid %s)\n' "$(pgrep -f 'qs -c end4-pC' | head -1)"
    else
        printf 'detenido\n'
    fi
    printf 'maple-shell: '
    if is_running; then
        printf 'corriendo (pid %s)\n' "$(pgrep -f 'maple-shell run' | head -1)"
    else
        printf 'detenido\n'
    fi
}

case "${1:-start}" in
    start)
        stop_quickshell
        start_maple
        ;;
    stop)
        stop_maple
        ;;
    revert)
        stop_maple
        start_quickshell
        ;;
    status)
        status
        ;;
    *)
        echo "uso: $0 {start|stop|revert|status}" >&2
        exit 2
        ;;
esac
