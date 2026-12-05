# Cereales

Monitor serial nativo (Rust + egui) con pestañas, pantalla dividida, ANSI, grabación a .txt
y un servidor MCP para que Claude vea y use el mismo log que tú.

## Descargas

En [Releases](../../releases) hay:

| Sistema | Archivo |
|---|---|
| Linux (Debian, Ubuntu, Mint…) | `cereales_<versión>_amd64.deb` (`sudo apt install ./cereales_*.deb`) |
| Linux (cualquiera) | `cereales-<versión>-x86_64.AppImage` (darle permiso de ejecución) |
| Windows | `cereales-<versión>-windows-x86_64.exe` (portable, no requiere instalación) |

En Linux, para abrir los puertos sin `sudo` el usuario debe estar en el grupo `dialout`
(`sudo usermod -aG dialout $USER` y volver a iniciar sesión).

## Compilar y ejecutar

```bash
cargo build --release
./target/release/cereal            # MCP en http://127.0.0.1:7878/mcp
./target/release/cereal --mcp-port 7900
./target/release/cereal --no-mcp
```

Requiere `libudev-dev` y `pkg-config` (enumeración de puertos USB).

## Uso

- **+ Abrir monitor** crea una pestaña nueva y propone el primer puerto libre.
- **Distribución**: Pestañas / Lado a lado / Apilados / Cuadrícula (2×2 con 4 monitores).
  También puedes arrastrar una pestaña al borde de otro panel para dividirlo.
- Barra de cada monitor: vista Text/Hex, puerto (⟳ refresca), baud (lista + valor libre,
  cambio en caliente), fin de línea, Iniciar/Detener, limpiar, autoscroll, timestamps,
  ajuste de línea, reconexión automática (útil al flashear), grabar ⏺, ⚙ más opciones, filtro.
- ⚙: data bits, stop bits, paridad, flujo, DTR, RTS, Reset (pulso RTS estilo ESP32),
  carpeta de logs (por defecto `~/cereales-logs`), abrir carpeta, guardar buffer a .txt,
  grabar con o sin ANSI.
- Caja de envío: Enter envía, ↑/↓ historial, botón HEX para enviar bytes (`01 02 ff`).
- El texto del log se puede seleccionar y copiar.
- Se recuerdan los monitores, su configuración y la distribución entre sesiones (no se conectan solos).

## MCP

```bash
claude mcp add --transport http cereales http://127.0.0.1:7878/mcp
```

El botón 📋 arriba a la derecha copia ese comando. La app tiene que estar abierta.

| Herramienta | Qué hace |
|---|---|
| `list_ports` | puertos del sistema con descripción USB |
| `list_monitors` | monitores abiertos: id, puerto, baud, estado, rango de líneas |
| `read_log` | últimas N líneas o desde `since_line`; `grep` (regex); devuelve `next_line` |
| `wait_for` | espera una línea que coincida con una regex |
| `send` | envía texto (o hex); con `expect` espera la respuesta sin carreras |
| `open_monitor` / `close_monitor` | abre/cierra una pestaña |
| `start` / `stop` | conecta/libera el puerto (p. ej. para flashear) |
| `set_config` | baud, DTR, RTS, paridad, puerto, fin de línea… |
| `reset_device` | pulso RTS/DTR (reset ESP32) |
| `clear`, `recording` | limpiar log, grabar a .txt |

Los monitores se identifican por id (`"2"`) o por puerto (`"/dev/ttyUSB0"` o `"ttyUSB0"`).
Lo que envía Claude aparece en tu log con el prefijo `[claude]`.

## Prueba sin hardware

```bash
socat -d -d pty,raw,echo=0,link=/tmp/ttyA pty,raw,echo=0,link=/tmp/ttyB &
# abre /tmp/ttyA en Cereales y escribe en /tmp/ttyB
printf '\e[32mI (10) ok\e[0m\r\n' > /tmp/ttyB
```

## Licencia

GPL-3.0 o posterior. Ver [LICENSE](LICENSE).
