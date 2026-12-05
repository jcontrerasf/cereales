//! Servidor MCP mínimo (transporte "Streamable HTTP", respuestas JSON) dentro de la app.
//! Claude lee exactamente los mismos buffers que se ven en pantalla.
//!
//! Registro en Claude Code:  claude mcp add --transport http cereales http://127.0.0.1:7878/mcp

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::app::{AppReq, Shared};
use crate::buffer::Kind;
use crate::monitor::{LineEnding, Monitor, Parity, SerialConfig, list_ports, parse_hex};

const PROTOCOL: &str = "2025-06-18";
const MAX_READ_LINES: usize = 2000;
const TAG: &str = "[claude] ";

pub fn serve(shared: Arc<Shared>, port: u16) -> Result<String, String> {
    let addr = format!("127.0.0.1:{port}");
    let server =
        tiny_http::Server::http(&addr).map_err(|e| format!("no se pudo abrir {addr}: {e}"))?;
    let server = Arc::new(server);
    std::thread::Builder::new()
        .name("mcp".into())
        .spawn(move || {
            for req in server.incoming_requests() {
                let shared = Arc::clone(&shared);
                // Un hilo por petición: wait_for puede bloquear varios segundos.
                std::thread::spawn(move || handle_http(req, &shared));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(format!("http://{addr}/mcp"))
}

fn header(name: &str, value: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn handle_http(mut req: tiny_http::Request, shared: &Shared) {
    use tiny_http::{Method, Response};
    // Evita DNS rebinding: solo orígenes locales.
    if let Some(origin) = req.headers().iter().find(|h| h.field.equiv("Origin")) {
        let o = origin.value.as_str();
        if !(o.starts_with("http://127.0.0.1") || o.starts_with("http://localhost")) {
            let _ = req.respond(Response::from_string("forbidden origin").with_status_code(403));
            return;
        }
    }
    let path = req.url().split('?').next().unwrap_or("").to_string();
    if path != "/mcp" && path != "/" {
        let _ = req.respond(Response::from_string("not found").with_status_code(404));
        return;
    }
    match req.method() {
        Method::Post => {}
        Method::Delete => {
            let _ = req.respond(Response::empty(200));
            return;
        }
        _ => {
            // Sin stream SSE del servidor: el cliente usa solo POST.
            let _ = req.respond(Response::empty(405).with_header(header("Allow", "POST, DELETE")));
            return;
        }
    }
    let mut body = String::new();
    if req.as_reader().read_to_string(&mut body).is_err() {
        let _ = req.respond(Response::from_string("bad body").with_status_code(400));
        return;
    }
    let msg: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => {
            let r = rpc_error(Value::Null, -32700, &format!("parse error: {e}"));
            let _ = req.respond(json_response(&r));
            return;
        }
    };
    let out = match msg {
        Value::Array(items) => {
            let rs: Vec<Value> = items
                .into_iter()
                .filter_map(|m| handle_rpc(m, shared))
                .collect();
            if rs.is_empty() {
                None
            } else {
                Some(Value::Array(rs))
            }
        }
        m => handle_rpc(m, shared),
    };
    let _ = match out {
        Some(v) => req.respond(json_response(&v)),
        None => req.respond(Response::empty(202)),
    };
}

fn json_response(v: &Value) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    tiny_http::Response::from_data(serde_json::to_vec(v).unwrap())
        .with_header(header("Content-Type", "application/json"))
}

fn rpc_error(id: Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}})
}

fn handle_rpc(msg: Value, shared: &Shared) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let id = id?; // notificaciones (sin id) → 202 sin cuerpo
    let result = match method {
        "initialize" => {
            let ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL);
            Ok(json!({
                "protocolVersion": ver,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "cereales", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Monitor serial compartido con el usuario. list_monitors para ver los \
                    puertos abiertos; read_log con since_line=next_line para seguir el log de forma \
                    incremental; wait_for para esperar un patrón tras enviar un comando o resetear."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            Ok(match call_tool(name, &args, shared) {
                Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            })
        }
        _ => Err(rpc_error(
            id.clone(),
            -32601,
            &format!("método desconocido: {method}"),
        )),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => e,
    })
}

fn tools() -> Value {
    let monitor = json!({"type": "string", "description": "id del monitor (ej. \"1\") o puerto (\"/dev/ttyUSB0\" o \"ttyUSB0\")"});
    json!([
        {
            "name": "list_ports",
            "description": "Lista los puertos serie del sistema con su descripción USB.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "list_monitors",
            "description": "Lista los monitores abiertos en la app (pestañas): id, puerto, baud, estado y rango de líneas.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "read_log",
            "description": "Lee el log de un monitor (texto sin ANSI, cada línea con su número global y hora). \
                Sin since_line devuelve las últimas `tail` líneas. Con since_line devuelve desde esa línea. \
                La respuesta trae next_line para la siguiente lectura incremental. TX = enviado, ## = mensaje del monitor.",
            "inputSchema": {"type": "object", "properties": {
                "monitor": monitor,
                "since_line": {"type": "integer", "description": "número de línea desde el que leer (incluido)"},
                "tail": {"type": "integer", "description": "cuántas líneas finales devolver si no hay since_line (def. 200)"},
                "grep": {"type": "string", "description": "regex: solo líneas que coincidan"},
                "max_lines": {"type": "integer", "description": "máximo de líneas a devolver (def. y tope 2000)"},
                "timestamps": {"type": "boolean", "description": "incluir hora (def. true)"}
            }, "required": ["monitor"]}
        },
        {
            "name": "wait_for",
            "description": "Espera hasta que aparezca una línea que coincida con la regex (o timeout). Devuelve las líneas nuevas hasta la coincidencia. Para esperar la respuesta a un comando usa send con expect, o pasa since_line=next_line de la llamada previa.",
            "inputSchema": {"type": "object", "properties": {
                "monitor": monitor,
                "pattern": {"type": "string", "description": "regex"},
                "timeout_s": {"type": "number", "description": "def. 10, máx. 300"},
                "since_line": {"type": "integer", "description": "buscar desde esta línea (def. desde ahora)"}
            }, "required": ["monitor", "pattern"]}
        },
        {
            "name": "send",
            "description": "Envía texto al dispositivo (se agrega el fin de línea del monitor salvo que se indique otro). Queda visible en el log del usuario con prefijo [claude].",
            "inputSchema": {"type": "object", "properties": {
                "monitor": monitor,
                "text": {"type": "string"},
                "line_ending": {"type": "string", "enum": ["None", "LF", "CR", "CRLF"]},
                "hex": {"type": "boolean", "description": "interpretar text como bytes hex (\"01 02 ff\"), sin fin de línea"},
                "expect": {"type": "string", "description": "regex: tras enviar, espera una línea que coincida y devuelve la respuesta (sin carreras)"},
                "timeout_s": {"type": "number", "description": "para expect: def. 10, máx. 300"}
            }, "required": ["monitor", "text"]}
        },
        {
            "name": "open_monitor",
            "description": "Abre una pestaña nueva para un puerto y empieza a monitorear. Si ya hay un monitor en ese puerto, lo reutiliza.",
            "inputSchema": {"type": "object", "properties": {
                "port": {"type": "string"},
                "baud": {"type": "integer", "description": "def. 115200"}
            }, "required": ["port"]}
        },
        {
            "name": "start", "description": "Conecta (inicia el monitoreo) de un monitor existente.",
            "inputSchema": {"type": "object", "properties": {"monitor": monitor}, "required": ["monitor"]}
        },
        {
            "name": "stop", "description": "Desconecta un monitor (libera el puerto, p. ej. para flashear).",
            "inputSchema": {"type": "object", "properties": {"monitor": monitor}, "required": ["monitor"]}
        },
        {
            "name": "close_monitor", "description": "Cierra la pestaña del monitor.",
            "inputSchema": {"type": "object", "properties": {"monitor": monitor}, "required": ["monitor"]}
        },
        {
            "name": "set_config",
            "description": "Cambia la configuración serial. baud/dtr/rts se aplican en caliente; port/data_bits/stop_bits/parity reconectan.",
            "inputSchema": {"type": "object", "properties": {
                "monitor": monitor,
                "port": {"type": "string"},
                "baud": {"type": "integer"},
                "data_bits": {"type": "integer", "enum": [5, 6, 7, 8]},
                "stop_bits": {"type": "integer", "enum": [1, 2]},
                "parity": {"type": "string", "enum": ["None", "Odd", "Even"]},
                "dtr": {"type": "boolean"},
                "rts": {"type": "boolean"},
                "line_ending": {"type": "string", "enum": ["None", "LF", "CR", "CRLF"]},
                "auto_reconnect": {"type": "boolean"},
                "log_auto": {"type": "boolean", "description": "Grabar a .txt automáticamente al abrir el monitor (y empezar ahora si no graba)"}
            }, "required": ["monitor"]}
        },
        {
            "name": "reset_device",
            "description": "Resetea el dispositivo con un pulso en RTS (EN) manteniendo DTR (IO0) alto, como esptool.",
            "inputSchema": {"type": "object", "properties": {"monitor": monitor}, "required": ["monitor"]}
        },
        {
            "name": "clear", "description": "Limpia el log del monitor (también en pantalla).",
            "inputSchema": {"type": "object", "properties": {"monitor": monitor}, "required": ["monitor"]}
        },
        {
            "name": "recording",
            "description": "Inicia o detiene la grabación del log a .txt. Devuelve la ruta del archivo.",
            "inputSchema": {"type": "object", "properties": {"monitor": monitor, "on": {"type": "boolean"}}, "required": ["monitor", "on"]}
        }
    ])
}

fn arg_str<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

fn arg_u64(a: &Value, k: &str) -> Option<u64> {
    a.get(k).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

fn arg_bool(a: &Value, k: &str) -> Option<bool> {
    a.get(k).and_then(Value::as_bool)
}

fn get_monitor(shared: &Shared, a: &Value) -> Result<Arc<Monitor>, String> {
    let key = match a.get("monitor") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err("falta `monitor`".into()),
    };
    shared
        .find(&key)
        .ok_or_else(|| format!("no existe el monitor `{key}`; usa list_monitors"))
}

fn monitor_info(m: &Monitor) -> Value {
    let c = m.cfg();
    let b = m.buf();
    json!({
        "id": m.id,
        "port": c.port,
        "baud": c.baud,
        "format": format!("{}{}{}", c.data_bits, match c.parity { Parity::None => "N", Parity::Odd => "O", Parity::Even => "E" }, c.stop_bits),
        "dtr": c.dtr, "rts": c.rts,
        "line_ending": c.line_ending.label(),
        "connected": m.is_connected(),
        "running": m.is_running(),
        "auto_reconnect": c.auto_reconnect,
        "log_auto": c.log_auto,
        "first_line": b.first_no(),
        "next_line": b.complete_end_no(),
        "recording": b.sink.as_ref().map(|s| s.path.display().to_string()),
    })
}

fn fmt_line(no: u64, l: &crate::buffer::Line, ts: bool) -> String {
    let tag = match l.kind {
        Kind::Rx => "",
        Kind::Tx => "TX ",
        Kind::Sys => "## ",
    };
    if ts {
        format!("{no}: [{}] {tag}{}", l.fmt_ts(), l.text)
    } else {
        format!("{no}: {tag}{}", l.text)
    }
}

fn call_tool(name: &str, a: &Value, shared: &Shared) -> Result<String, String> {
    match name {
        "list_ports" => {
            let v: Vec<Value> = list_ports()
                .into_iter()
                .map(|(p, d)| json!({"port": p, "description": d}))
                .collect();
            Ok(serde_json::to_string_pretty(&v).unwrap())
        }
        "list_monitors" => {
            let v: Vec<Value> = shared
                .monitors
                .read()
                .unwrap()
                .iter()
                .map(|m| monitor_info(m))
                .collect();
            Ok(serde_json::to_string_pretty(&v).unwrap())
        }
        "read_log" => {
            let m = get_monitor(shared, a)?;
            let ts = arg_bool(a, "timestamps").unwrap_or(true);
            let max = arg_u64(a, "max_lines")
                .map_or(MAX_READ_LINES, |n| (n as usize).clamp(1, MAX_READ_LINES));
            let re = match arg_str(a, "grep") {
                Some(p) => Some(regex::Regex::new(p).map_err(|e| format!("regex inválida: {e}"))?),
                None => None,
            };
            let b = m.buf();
            let end = b.end_no();
            let (start, from_tail) = match arg_u64(a, "since_line") {
                Some(s) => (s.max(b.first_no()), false),
                None => {
                    let tail = arg_u64(a, "tail").unwrap_or(200) as usize;
                    (
                        end.saturating_sub(tail.min(max) as u64).max(b.first_no()),
                        true,
                    )
                }
            };
            let mut out = Vec::new();
            let mut next = start;
            let mut truncated = false;
            for no in start..end {
                let l = b.get(no).unwrap();
                let is_open = no + 1 == end && b.complete_end_no() < end;
                if is_open && !from_tail {
                    break; // la línea abierta se devuelve cuando esté completa
                }
                if re.as_ref().is_none_or(|r| r.is_match(&l.text)) {
                    if out.len() >= max {
                        truncated = true;
                        break;
                    }
                    let mut s = fmt_line(no, l, ts);
                    if is_open {
                        s.push_str("  «sin \\n aún»");
                    }
                    out.push(s);
                }
                if !is_open {
                    next = no + 1;
                }
            }
            let mut head = format!(
                "monitor #{} {} · {} · líneas {}..{} · next_line={}",
                m.id,
                m.cfg().port,
                if m.is_connected() {
                    "conectado"
                } else {
                    "desconectado"
                },
                b.first_no(),
                end,
                next
            );
            if let Some(s) = arg_u64(a, "since_line")
                && s < b.first_no()
            {
                head.push_str(&format!(
                    " · AVISO: se perdieron {} líneas (buffer circular)",
                    b.first_no() - s
                ));
            }
            if truncated {
                head.push_str(" · truncado: vuelve a leer con since_line=next_line");
            }
            Ok(format!("{head}\n{}", out.join("\n")))
        }
        "wait_for" => {
            let m = get_monitor(shared, a)?;
            let pat = arg_str(a, "pattern").ok_or("falta `pattern`")?;
            let cursor = arg_u64(a, "since_line").unwrap_or_else(|| m.buf().complete_end_no());
            wait_lines(&m, pat, cursor, a)
        }
        "send" => {
            let m = get_monitor(shared, a)?;
            let text = arg_str(a, "text").ok_or("falta `text`")?;
            // Cursor tomado antes de escribir: la respuesta no puede perderse.
            let cursor = m.buf().complete_end_no();
            let sent = if arg_bool(a, "hex").unwrap_or(false) {
                let bytes = parse_hex(text)?;
                m.send(&bytes, &format!("{TAG}[hex] {text}"))?;
                format!("enviados {} bytes", bytes.len())
            } else {
                let le = match arg_str(a, "line_ending") {
                    Some(s) => LineEnding::parse(s).ok_or("line_ending inválido")?,
                    None => m.cfg().line_ending,
                };
                let mut b = text.as_bytes().to_vec();
                b.extend_from_slice(le.bytes());
                m.send(&b, &format!("{TAG}{text}"))?;
                format!("enviado ({})", le.label())
            };
            match arg_str(a, "expect") {
                Some(pat) => wait_lines(&m, pat, cursor, a).map(|r| format!("{sent}\n{r}")),
                None => Ok(format!("{sent} · respuesta desde next_line={cursor}")),
            }
        }
        "open_monitor" => {
            let port = arg_str(a, "port").ok_or("falta `port`")?;
            let port = if port.starts_with('/') {
                port.to_string()
            } else {
                format!("/dev/{port}")
            };
            let baud = arg_u64(a, "baud").map(|b| b as u32);
            if let Some(m) = shared.find(&port) {
                if let Some(b) = baud {
                    m.update_cfg(|c| c.baud = b);
                }
                m.start();
                let _ = shared.requests.send(AppReq::Focus(m.id));
                shared.ctx.request_repaint();
                return Ok(format!(
                    "ya existía; monitor #{}\n{}",
                    m.id,
                    monitor_info(&m)
                ));
            }
            let cfg = SerialConfig {
                port,
                baud: baud.unwrap_or(115200),
                ..Default::default()
            };
            let m = shared.new_monitor(cfg);
            m.sys(&format!("{TAG}abrió este monitor"));
            m.start();
            let _ = shared.requests.send(AppReq::Add(Arc::clone(&m)));
            shared.ctx.request_repaint();
            std::thread::sleep(Duration::from_millis(150));
            Ok(format!("monitor #{} abierto\n{}", m.id, monitor_info(&m)))
        }
        "start" => {
            let m = get_monitor(shared, a)?;
            m.start();
            std::thread::sleep(Duration::from_millis(150));
            Ok(monitor_info(&m).to_string())
        }
        "stop" => {
            let m = get_monitor(shared, a)?;
            m.sys(&format!("{TAG}detuvo el monitor"));
            m.stop();
            Ok(monitor_info(&m).to_string())
        }
        "close_monitor" => {
            let m = get_monitor(shared, a)?;
            let _ = shared.requests.send(AppReq::Close(m.id));
            shared.ctx.request_repaint();
            Ok(format!("monitor #{} cerrado", m.id))
        }
        "set_config" => {
            let m = get_monitor(shared, a)?;
            let parity = match arg_str(a, "parity") {
                Some("None") => Some(Parity::None),
                Some("Odd") => Some(Parity::Odd),
                Some("Even") => Some(Parity::Even),
                Some(p) => return Err(format!("parity inválida: {p}")),
                None => None,
            };
            let le = match arg_str(a, "line_ending") {
                Some(s) => Some(LineEnding::parse(s).ok_or("line_ending inválido")?),
                None => None,
            };
            m.update_cfg(|c| {
                if let Some(p) = arg_str(a, "port") {
                    c.port = if p.starts_with('/') {
                        p.into()
                    } else {
                        format!("/dev/{p}")
                    };
                }
                if let Some(b) = arg_u64(a, "baud") {
                    c.baud = b as u32;
                }
                if let Some(b) = arg_u64(a, "data_bits") {
                    c.data_bits = b as u8;
                }
                if let Some(b) = arg_u64(a, "stop_bits") {
                    c.stop_bits = b as u8;
                }
                if let Some(p) = parity {
                    c.parity = p;
                }
                if let Some(v) = arg_bool(a, "dtr") {
                    c.dtr = v;
                }
                if let Some(v) = arg_bool(a, "rts") {
                    c.rts = v;
                }
                if let Some(l) = le {
                    c.line_ending = l;
                }
                if let Some(v) = arg_bool(a, "auto_reconnect") {
                    c.auto_reconnect = v;
                }
                if let Some(v) = arg_bool(a, "log_auto") {
                    c.log_auto = v;
                }
            });
            if arg_bool(a, "log_auto") == Some(true) && m.recording().is_none() {
                m.start_recording()?;
            }
            m.sys(&format!("{TAG}cambió la configuración"));
            Ok(monitor_info(&m).to_string())
        }
        "reset_device" => {
            let m = get_monitor(shared, a)?;
            let next = m.buf().complete_end_no();
            m.reset_device()?;
            Ok(format!("reset enviado · lee desde next_line={next}"))
        }
        "clear" => {
            let m = get_monitor(shared, a)?;
            m.buf().clear();
            m.sys(&format!("{TAG}limpió el log"));
            Ok(format!("limpio · next_line={}", m.buf().complete_end_no()))
        }
        "recording" => {
            let m = get_monitor(shared, a)?;
            if arg_bool(a, "on").unwrap_or(true) {
                if let Some(p) = m.recording() {
                    return Ok(format!("ya grabando en {}", p.display()));
                }
                Ok(format!("grabando en {}", m.start_recording()?.display()))
            } else {
                let p = m.recording();
                m.stop_recording();
                Ok(match p {
                    Some(p) => format!("grabación cerrada: {}", p.display()),
                    None => "no estaba grabando".into(),
                })
            }
        }
        _ => Err(format!("herramienta desconocida: {name}")),
    }
}

/// Espera una línea completa que coincida con `pat` a partir de `cursor`.
fn wait_lines(m: &Monitor, pat: &str, mut cursor: u64, a: &Value) -> Result<String, String> {
    let re = regex::Regex::new(pat).map_err(|e| format!("regex inválida: {e}"))?;
    let timeout = a
        .get("timeout_s")
        .and_then(Value::as_f64)
        .unwrap_or(10.0)
        .clamp(0.1, 300.0);
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    let mut seen = Vec::new();
    loop {
        {
            let b = m.buf();
            cursor = cursor.max(b.first_no());
            let end = b.complete_end_no();
            while cursor < end {
                let l = b.get(cursor).unwrap();
                if seen.len() < 200 {
                    seen.push(fmt_line(cursor, l, true));
                }
                if re.is_match(&l.text) {
                    return Ok(format!(
                        "COINCIDENCIA en línea {cursor} · next_line={}\n{}",
                        cursor + 1,
                        seen.join("\n")
                    ));
                }
                cursor += 1;
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timeout de {timeout}s sin coincidencia · next_line={cursor}\n{}",
                seen.join("\n")
            ));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}
