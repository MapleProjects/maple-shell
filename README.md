# maple-shell

Shell nativo en **Rust** para Hyprland. Reemplazo de Quickshell/end4-pC con
módulos aislados en procesos independientes, render por CPU y personalización
centralizada.

**124 MB de RAM** en funcionamiento completo, frente a los **356.7 MB** de
Quickshell con end4-pC.

## Por qué

Quickshell carga toda la interfaz en un único proceso QML con motor Qt: ~350 MB
y un fallo en cualquier módulo tumba la shell entera. maple-shell reparte esa
responsabilidad:

- **Un proceso por módulo.** Si `notifications` muere, la barra sigue viva.
- **Render por CPU.** `wl_shm` + cairo/pango. Sin Qt, sin QML, sin GPU.
- **Personalización centralizada.** Un solo `Theme` alimenta los 18 módulos;
  ningún módulo hardcodea un color.
- **Actualización modular.** Cada componente se valida por `sha256` contra el
  manifest del release, así solo se descarga lo que cambió.

## Arquitectura

```
crates/
├── theme/       # tokens: paleta M3, transparencia, redondeo, tamaños, fuentes, animación
├── config/      # config.json + sección personalization + importador end4-pC
├── ipc/         # bus pub/sub sobre socket Unix, con estado retenido
├── core/        # runtime Wayland: wlr-layer-shell + wl_shm + cairo/pango
├── updater/     # manifest GitHub + sha256 + swap atómico + rollback
├── providers/   # 18 colectores de estado del sistema
├── modules/     # 18 módulos de interfaz
└── maple-shell/ # supervisor + CLI
```

### El bus IPC

Un socket Unix en `$XDG_RUNTIME_DIR/maple-shell/bus.sock` transporta mensajes
JSON por línea. Los **providers** publican estado (`hyprland.workspaces`,
`audio.state`, `network.wifi_list`…); los **módulos** se suscriben por prefijo.

El bus **retiene el último mensaje de cada topic** y lo reproduce a quien se
suscriba después. Sin esto, un módulo que arranca dos segundos tarde nunca
recibiría el estado inicial y la barra aparecería vacía.

23 topics activos: `hyprland.*` (6), `audio`, `network.*` (2), `bluetooth`,
`battery`, `resources`, `media`, `brightness`, `clipboard`, `keyboard`, `idle`,
`system`, `tray`, `weather`, `updates`, `clock`, `notifications.*`, `theme`.

### Modelo de procesos

El supervisor (`maple-shell run`) arranca el bus, los 18 providers en hilos y
los módulos residentes como procesos hijos. Los módulos on-demand
(`settings`, `wifi`, `session`, `sidebar`, `media`) se lanzan al
pulsar su atajo y mueren al cerrarse: coste 0 MB mientras están ocultos.

Un `flock` sobre `supervisor.lock` impide dos instancias (dos barras
superpuestas).

## Módulos

| Módulo | Qué hace |
|---|---|
| `bar` | Barra vertical 46px: workspaces con iconos de app, CPU/RAM, reloj, estado, power, botón del launcher |
| `settings` | **SUPER+I** — configuración del sistema con 8 pestañas |
| `sidebar` | Panel derecho: quick toggles, volumen/brillo, batería, calendario, pomodoro, notificaciones |
| `notifications` | Popups con historial persistente, urgencia, timeout y No molestar |
| `media` | Controles de reproducción con carátula y progreso |
| `overview` | Grid de ventanas reales + búsqueda de ventanas y portapapeles |
| `wifi` | Lista de redes nmcli, conexión con contraseña, toggle de radio |
| `session` | Bloquear, cerrar sesión, suspender, reiniciar, apagar |
| `lock` | Pantalla de bloqueo con **autenticación PAM real** |
| `polkit` | Diálogo de autenticación de privilegios |
| `corners` | Zonas activas invisibles en las esquinas |
| `background` | Fondo de pantalla (hyprpaper/swaybg) |
| `dock` | Dock inferior con apps fijadas e indicadores de ejecución |
| `osd` | Indicador en pantalla de volumen/brillo |
| `wallpaper` | Selector de fondos |
| `pam` | Autenticación PAM por FFI (usado por `lock`) |

## Providers

`hyprland` · `audio` · `network` · `bluetooth` · `battery` · `resources` ·
`media` · `brightness` · `clipboard` · `keyboard` · `idle` · `system` · `tray` ·
`weather` · `updates` · `clock` · `notifications` · `media`

Implementan dos servicios D-Bus propios:

- `org.freedesktop.Notifications` — maple-shell **es** el daemon de
  notificaciones (reemplaza dunst/mako).
- `org.kde.StatusNotifierWatcher` — host de iconos de bandeja.

## Personalización

Todo token visual vive en `crates/theme` y se resuelve desde la sección
`personalization` de `~/.config/maple-shell/config.json`:

```json
{
  "personalization": {
    "colors": { "primary": "#B1C5FF" },
    "transparency": {
      "enabled": true,
      "automatic": false,
      "background_transparency": 0.35,
      "content_transparency": 1.0
    },
    "rounding": { "scale": 1.0 },
    "sizes": { "scale": 1.0 },
    "fonts": { "scale": 1.0, "main": "Google Sans Flex" },
    "animation": { "speed": 1.0, "enabled": true },
    "ui_scale": 1.0
  }
}
```

**`ui_scale`** es el multiplicador maestro: escala tamaños, fuentes y redondeo
juntos (clamp `0.5..=2.0`). Un solo control redimensiona la shell entera sin
romper el layout.

La paleta M3 se lee de `material_colors.scss` (matugen) y los overrides de
`personalization.colors` se aplican encima. Si no hay paleta, usa un fallback
oscuro completo.

### Menú de configuración (SUPER+I)

App de ajustes con navegación lateral y **8 pestañas**: Personalización,
General, Barra, Escritorio, Interfaz, Servicios, Hyprland, Acerca de.

Los sliders aplican **en tiempo real**: cada ajuste escribe `config.json` y
publica `theme.changed` en el bus, así que todos los módulos repintan al
instante. El panel no oscurece la pantalla y es opaco para seguir siendo
legible aunque subas la transparencia.

## Capturas

| Menú WiFi | Menú de sesión |
|---|---|
| ![WiFi](docs/screenshots/wifi.png) | ![Sesión](docs/screenshots/session.png) |

| Autenticación polkit | Pantalla de bloqueo |
|---|---|
| ![Polkit](docs/screenshots/polkit.png) | ![Lock](docs/screenshots/lock.png) |

| Overview con ventanas reales | Pantalla de bloqueo |
|---|---|
| ![Overview](docs/screenshots/overview.png) | ![Lock](docs/screenshots/lock.png) |

## Instalación

```bash
git clone https://github.com/MapleProjects/maple-shell
cd maple-shell
./install.sh
```

Dependencias (Arch):

```bash
sudo pacman -S hyprland networkmanager wireplumber brightnessctl \
               playerctl cliphist grim
```

El instalador compila, instala el binario en `~/.local/bin`, el servicio
systemd de usuario, la config por defecto y el script de transición.

### Arranque

```bash
systemctl --user enable --now maple-shell.service
```

Para migrar desde Quickshell sin perder la sesión:

```bash
maple-shell-transition start    # cierra quickshell, arranca maple-shell
maple-shell-transition status   # qué está corriendo
maple-shell-transition revert   # vuelve atrás
```

## CLI

```bash
maple-shell run                 # supervisor completo
maple-shell bar                 # un módulo suelto
maple-shell theme               # imprime el tema resuelto en JSON
maple-shell import              # migra end4-pC / caelestia

maple-shell toggle-settings     # SUPER+I
maple-shell toggle-wifi
maple-shell toggle-session
maple-shell toggle-sidebar
maple-shell toggle-media

maple-shell update check        # compara hashes: ¿qué cambió?
maple-shell update apply        # descarga y hace swap atómico
maple-shell update rollback bar # vuelve a la versión anterior de un componente
```

## Atajos

| Atajo | Acción |
|---|---|
| `SUPER + I` | Configuración del sistema |
| `SUPER + N` | Sidebar derecha |
| `SUPER + M` | Controles de medios |
| `SUPER + SHIFT + W` | Menú WiFi |
| `SUPER + SHIFT + S` | Captura de región |
| `CTRL + ALT + Delete` | Menú de sesión |
| `SUPER + D` | maple-launcher |

## Actualización modular

Cada release publica un `manifest.json` con el `sha256` de cada componente:

```json
{
  "version": "0.3.0",
  "components": {
    "bar": { "version": "0.3.0", "sha256": "…", "url": "…", "size": 812345 }
  }
}
```

`maple-shell update check` compara el hash de lo instalado con el manifest y
devuelve solo los componentes cambiados. `update apply` descarga, **verifica el
hash** y hace swap atómico (`escritura a .new` + `rename`), guardando el
binario anterior como `.bak` para poder hacer `rollback`.

El workflow `.github/workflows/release.yml` construye y publica el manifest al
empujar un tag `v*`.

## Integración con maple-launcher

El botón del launcher en la barra habla por el socket
`$XDG_RUNTIME_DIR/maple-launcher.sock` (`toggle`), así que las apps se lanzan
aisladas en `app.slice` con `systemd-run --user`.

## Tests

```bash
cargo test
```

29 tests: bus (filtrado, estado retenido, fan-out), updater (plan por hash,
rollback, manifest) y config (roundtrip, defaults, clamp de `ui_scale`,
propagación al tema).

## Consumo

| Componente | RAM |
|---|---|
| supervisor | ~10 MB |
| bar | ~42 MB |
| notifications | ~13 MB |
| osd | ~12 MB |
| media | ~12 MB |
| corners | ~11 MB |
| background | ~11 MB |
| **total** | **~124 MB** |
| Quickshell end4-pC | 356.7 MB |

## Limitaciones conocidas

- `dock` usa la inicial de la app como icono: no carga `.desktop`/PNG todavía.
- `wallpaper` lista fondos pero no genera miniaturas.
- `polkit` muestra el diálogo pero delega la autenticación al agente del sistema.
- Las capturas de pantalla usan el script existente `~/.local/bin/screenshot`
  (slurp + grim + wl-copy). maple-shell **no** incluye su propio selector:
  duplicar ese atajo rompía `SUPER + SHIFT + S`.

## Licencia

MIT
