# maple-shell

Shell nativo en Rust para Hyprland: reemplazo de Quickshell/end4-pC con
módulos aislados en procesos separados, render por CPU (`wl_shm` + cairo/pango)
y personalización centralizada.

## Arquitectura

```
crates/
├── theme/       # tokens centralizados: M3 colors, transparencia, rounding, sizes, fonts, animation
├── config/      # config.json + sección personalization + importador end4-pC/caelestia
├── ipc/         # bus pub/sub sobre socket Unix ($XDG_RUNTIME_DIR/maple-shell/bus.sock)
├── core/        # runtime Wayland: wlr-layer-shell + wl_shm + cairo/pango + damage tracking
├── updater/     # manifest GitHub + verificación sha256 + swap atómico por componente
├── providers/   # hyprland (socket2.sock), clock, resources (/proc, /sys)
├── modules/     # bar, dock, notifications, osd, overview, lock, wallpaper, settings
└── maple-shell/ # supervisor + CLI
```

### Personalización centralizada

Todo token visual vive en `crates/theme` y se resuelve desde la sección
`personalization` de `~/.config/maple-shell/config.json`. Ningún módulo
hardcodea colores, radios, tamaños ni fuentes: todos reciben el mismo `Theme`.

```json
{
  "personalization": {
    "colors": { "primary": "#B1C5FF" },
    "palette_file": null,
    "transparency": {
      "enabled": true,
      "automatic": false,
      "background_transparency": 0.35,
      "content_transparency": 1.0
    },
    "rounding": { "scale": 1.0 },
    "sizes": { "scale": 1.0, "bar_height": 40 },
    "fonts": { "scale": 1.0, "main": "Google Sans Flex" },
    "animation": { "speed": 1.0, "enabled": true },
    "extra_background_tint": false,
    "wallpaper_vibrancy": 0.0
  }
}
```

La paleta M3 se lee de `material_colors.scss` (matugen) en
`~/.local/state/quickshell/user/generated/` o `~/.config/maple-shell/`, y los
overrides de `personalization.colors` se aplican encima.

### Módulos como procesos

El supervisor (`maple-shell run`) arranca el bus IPC, los providers y un
proceso por módulo habilitado. Un crash en `notifications` no tumba la barra, y
cada módulo se actualiza/reinicia de forma independiente.

### Actualización modular

CI publica por release un `manifest.json` con `sha256` por componente:

```json
{
  "version": "0.3.0",
  "components": {
    "bar": { "version": "0.3.0", "sha256": "…", "url": "…", "size": 812345 }
  }
}
```

```bash
maple-shell update check   # compara hashes instalados vs manifest
maple-shell update apply   # descarga y hace swap atómico solo de lo cambiado
```

## Uso

```bash
cargo build --release
./target/release/maple-shell import      # migra end4-pC/caelestia
./target/release/maple-shell theme       # imprime el tema resuelto
./target/release/maple-shell run         # supervisor completo
./target/release/maple-shell bar         # un módulo suelto
```

## Integración con maple-launcher

`modules.launcher.binary` apunta a `maple-launcher`; el botón de la barra lo
invoca por su socket existente (`$XDG_RUNTIME_DIR/maple-launcher.sock`).
