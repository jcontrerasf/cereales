//! Un monitor = configuración serial + buffer + hilo lector. Se comparte (Arc) entre la UI
//! y el servidor MCP, así ambos ven exactamente el mismo log.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use serde::{Deserialize, Serialize};

use crate::buffer::{Kind, LogBuffer, LogSink};

pub const BAUD_RATES: &[u32] = &[
    300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 74880, 115200, 230400, 250000, 460800,
    500000, 921600, 1000000, 1500000, 2000000, 3000000,
];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum LineEnding {
    None,
    #[default]
    Lf,
    Cr,
    CrLf,
}

impl LineEnding {
    pub const ALL: [LineEnding; 4] = [Self::None, Self::Lf, Self::Cr, Self::CrLf];
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Lf => "LF",
            Self::Cr => "CR",
            Self::CrLf => "CRLF",
        }
    }
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::None => b"",
            Self::Lf => b"\n",
            Self::Cr => b"\r",
            Self::CrLf => b"\r\n",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|l| l.label().eq_ignore_ascii_case(s))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum Flow {
    #[default]
    None,
    Software,
    Hardware,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct SerialConfig {
    pub port: String,
    pub baud: u32,
    pub data_bits: u8,
    pub stop_bits: u8,
    pub parity: Parity,
    pub flow: Flow,
    pub dtr: bool,
    pub rts: bool,
    pub line_ending: LineEnding,
    pub auto_reconnect: bool,
    pub log_dir: Option<PathBuf>,
    /// Al grabar: true = texto sin ANSI con timestamp, false = bytes crudos.
    pub log_strip_ansi: bool,
    /// Empieza a grabar solo al abrir el monitor (un archivo nuevo por sesión).
    pub log_auto: bool,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud: 115200,
            data_bits: 8,
            stop_bits: 1,
            parity: Parity::None,
            flow: Flow::None,
            dtr: true,
            rts: true,
            line_ending: LineEnding::Lf,
            auto_reconnect: true,
            log_dir: None,
            log_strip_ansi: true,
            log_auto: false,
        }
    }
}

enum Cmd {
    Write(Vec<u8>),
    Dtr(bool),
    Rts(bool),
    Baud(u32),
    Reset,
    Stop,
}

struct Link {
    tx: Sender<Cmd>,
    handle: JoinHandle<()>,
}

pub struct Monitor {
    pub id: u64,
    pub buf: Mutex<LogBuffer>,
    cfg: Mutex<SerialConfig>,
    link: Mutex<Option<Link>>,
    pub connected: AtomicBool,
    pub rx_bytes: AtomicU64,
    pub tx_bytes: AtomicU64,
    ctx: egui::Context,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Monitor {
    pub fn new(id: u64, cfg: SerialConfig, ctx: egui::Context) -> Arc<Self> {
        Arc::new(Self {
            id,
            buf: Mutex::new(LogBuffer::default()),
            cfg: Mutex::new(cfg),
            link: Mutex::new(None),
            connected: AtomicBool::new(false),
            rx_bytes: AtomicU64::new(0),
            tx_bytes: AtomicU64::new(0),
            ctx,
        })
    }

    pub fn buf(&self) -> MutexGuard<'_, LogBuffer> {
        lock(&self.buf)
    }

    pub fn cfg(&self) -> SerialConfig {
        lock(&self.cfg).clone()
    }

    pub fn title(&self) -> String {
        let c = lock(&self.cfg);
        let port = if c.port.is_empty() {
            "(sin puerto)".to_string()
        } else {
            Path::new(&c.port)
                .file_name()
                .map_or(c.port.clone(), |f| f.to_string_lossy().into_owned())
        };
        format!("#{} {port} · {}", self.id, c.baud)
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn is_running(&self) -> bool {
        lock(&self.link)
            .as_ref()
            .is_some_and(|l| !l.handle.is_finished())
    }

    pub fn sys(&self, msg: &str) {
        self.buf().push_line(Kind::Sys, msg);
        self.ctx.request_repaint();
    }

    /// Cambia la configuración. Baud, DTR y RTS se aplican en caliente; el resto reinicia
    /// la conexión si estaba abierta.
    pub fn update_cfg(self: &Arc<Self>, f: impl FnOnce(&mut SerialConfig)) {
        let (old, new) = {
            let mut c = lock(&self.cfg);
            let old = c.clone();
            f(&mut c);
            (old, c.clone())
        };
        if !self.is_running() {
            return;
        }
        let needs_restart = old.port != new.port
            || old.data_bits != new.data_bits
            || old.stop_bits != new.stop_bits
            || old.parity != new.parity
            || old.flow != new.flow;
        if needs_restart {
            self.stop();
            self.start();
            return;
        }
        if old.baud != new.baud {
            self.cmd(Cmd::Baud(new.baud));
        }
        if old.dtr != new.dtr {
            self.cmd(Cmd::Dtr(new.dtr));
        }
        if old.rts != new.rts {
            self.cmd(Cmd::Rts(new.rts));
        }
    }

    fn cmd(&self, c: Cmd) -> bool {
        lock(&self.link)
            .as_ref()
            .is_some_and(|l| l.tx.send(c).is_ok())
    }

    pub fn start(self: &Arc<Self>) {
        let mut link = lock(&self.link);
        if link.as_ref().is_some_and(|l| !l.handle.is_finished()) {
            return;
        }
        if lock(&self.cfg).port.is_empty() {
            drop(link);
            self.sys("Elige un puerto primero");
            return;
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        let me = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name(format!("serial-{}", self.id))
            .spawn(move || worker(me, rx))
            .expect("spawn serial thread");
        *link = Some(Link { tx, handle });
    }

    pub fn stop(&self) {
        let link = lock(&self.link).take();
        if let Some(l) = link {
            let _ = l.tx.send(Cmd::Stop);
            let _ = l.handle.join();
        }
        self.connected.store(false, Ordering::Relaxed);
    }

    /// Envía texto + fin de línea. `tag` se antepone en el eco del log (p. ej. "[claude] ").
    pub fn send(&self, payload: &[u8], echo: &str) -> Result<(), String> {
        if !self.is_connected() {
            return Err("el monitor no está conectado".into());
        }
        if !self.cmd(Cmd::Write(payload.to_vec())) {
            return Err("el hilo serial no responde".into());
        }
        self.buf().push_line(Kind::Tx, echo);
        self.ctx.request_repaint();
        Ok(())
    }

    pub fn reset_device(&self) -> Result<(), String> {
        if !self.is_connected() {
            return Err("el monitor no está conectado".into());
        }
        self.cmd(Cmd::Reset);
        Ok(())
    }

    // ---- grabación a archivo ----

    pub fn recording(&self) -> Option<PathBuf> {
        self.buf().sink.as_ref().map(|s| s.path.clone())
    }

    pub fn start_recording(&self) -> Result<PathBuf, String> {
        let cfg = self.cfg();
        let path = log_file_path(&cfg, "log");
        let sink = LogSink::create(path.clone(), cfg.log_strip_ansi).map_err(|e| e.to_string())?;
        self.buf().sink = Some(sink);
        self.sys(&format!("Grabando en {}", path.display()));
        Ok(path)
    }

    pub fn stop_recording(&self) {
        let sink = self.buf().sink.take();
        if let Some(mut s) = sink {
            s.flush();
            self.sys(&format!("Grabación cerrada: {}", s.path.display()));
        }
    }

    /// Vuelca lo que hay en pantalla a un .txt (sin ANSI).
    pub fn save_snapshot(&self) -> Result<PathBuf, String> {
        let cfg = self.cfg();
        let path = log_file_path(&cfg, "snapshot");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut out = String::new();
        {
            let b = self.buf();
            for i in 0..b.len() {
                let l = b.by_index(i);
                let tag = match l.kind {
                    Kind::Rx => "",
                    Kind::Tx => "TX ",
                    Kind::Sys => "## ",
                };
                out.push_str(&format!("[{}] {}{}\n", l.fmt_ts(), tag, l.text));
            }
        }
        std::fs::write(&path, out).map_err(|e| e.to_string())?;
        self.sys(&format!("Guardado {}", path.display()));
        Ok(path)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(s) = lock(&self.buf).sink.as_mut() {
            s.flush();
        }
    }
}

/// Completa un nombre corto de puerto: `ttyUSB0` → `/dev/ttyUSB0`. En Windows (`COM3`) queda igual.
pub fn normalize_port(p: &str) -> String {
    if cfg!(windows) || p.starts_with('/') {
        p.to_string()
    } else {
        format!("/dev/{p}")
    }
}

/// Abre una carpeta en el explorador de archivos del sistema.
pub fn open_folder(dir: &Path) {
    let cmd = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(dir).spawn();
}

pub fn default_log_dir() -> PathBuf {
    // En Windows no hay HOME: se usa la carpeta del usuario (USERPROFILE).
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("cereales-logs")
}

fn log_file_path(cfg: &SerialConfig, kind: &str) -> PathBuf {
    let dir = cfg.log_dir.clone().unwrap_or_else(default_log_dir);
    let port = Path::new(&cfg.port)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "serial".into());
    let ts = chrono::Local::now().format("%Y%m%d_%H%M%S");
    dir.join(format!("{port}_{ts}_{kind}.txt"))
}

fn open_port(cfg: &SerialConfig) -> serialport::Result<Box<dyn serialport::SerialPort>> {
    use serialport::{DataBits, FlowControl, StopBits};
    let data_bits = match cfg.data_bits {
        5 => DataBits::Five,
        6 => DataBits::Six,
        7 => DataBits::Seven,
        _ => DataBits::Eight,
    };
    let parity = match cfg.parity {
        Parity::None => serialport::Parity::None,
        Parity::Odd => serialport::Parity::Odd,
        Parity::Even => serialport::Parity::Even,
    };
    let flow = match cfg.flow {
        Flow::None => FlowControl::None,
        Flow::Software => FlowControl::Software,
        Flow::Hardware => FlowControl::Hardware,
    };
    let mut p = serialport::new(&cfg.port, cfg.baud)
        .data_bits(data_bits)
        .stop_bits(if cfg.stop_bits == 2 {
            StopBits::Two
        } else {
            StopBits::One
        })
        .parity(parity)
        .flow_control(flow)
        .timeout(Duration::from_millis(15))
        .open()?;
    let _ = p.write_data_terminal_ready(cfg.dtr);
    let _ = p.write_request_to_send(cfg.rts);
    Ok(p)
}

/// Hilo por puerto: lee, aplica comandos y reconecta si el dispositivo desaparece.
fn worker(m: Arc<Monitor>, rx: Receiver<Cmd>) {
    let mut buf = vec![0u8; 16 * 1024];
    let mut reported_wait = false;
    'outer: loop {
        let cfg = m.cfg();
        let mut port = match open_port(&cfg) {
            Ok(p) => p,
            Err(e) => {
                if !cfg.auto_reconnect {
                    m.sys(&format!("No se pudo abrir {}: {e}", cfg.port));
                    break;
                }
                if !reported_wait {
                    m.sys(&format!(
                        "No se pudo abrir {}: {e}. Reintentando…",
                        cfg.port
                    ));
                    reported_wait = true;
                }
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    _ => continue,
                }
            }
        };
        reported_wait = false;
        m.connected.store(true, Ordering::Relaxed);
        m.sys(&format!("Conectado a {} @ {}", cfg.port, cfg.baud));

        loop {
            loop {
                let cmd = match rx.try_recv() {
                    Ok(c) => c,
                    Err(crossbeam_channel::TryRecvError::Empty) => break,
                    Err(_) => break 'outer,
                };
                let res = match cmd {
                    Cmd::Stop => break 'outer,
                    Cmd::Write(b) => {
                        m.tx_bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
                        port.write_all(&b)
                            .and_then(|_| port.flush())
                            .map_err(|e| e.to_string())
                    }
                    Cmd::Dtr(v) => port.write_data_terminal_ready(v).map_err(|e| e.to_string()),
                    Cmd::Rts(v) => port.write_request_to_send(v).map_err(|e| e.to_string()),
                    Cmd::Baud(b) => port.set_baud_rate(b).map_err(|e| e.to_string()),
                    Cmd::Reset => {
                        // Secuencia típica ESP32: EN (RTS) a bajo 100 ms con IO0 (DTR) libre.
                        let c = m.cfg();
                        let _ = port.write_data_terminal_ready(false);
                        let _ = port.write_request_to_send(true);
                        std::thread::sleep(Duration::from_millis(100));
                        let _ = port.write_request_to_send(false);
                        std::thread::sleep(Duration::from_millis(20));
                        let _ = port.write_data_terminal_ready(c.dtr);
                        let _ = port.write_request_to_send(c.rts);
                        m.sys("Reset por DTR/RTS");
                        Ok(())
                    }
                };
                if let Err(e) = res {
                    m.sys(&format!("Error: {e}"));
                }
            }

            match port.read(&mut buf) {
                Ok(0) => {
                    if !Path::new(&cfg.port).exists() {
                        m.sys("Dispositivo desconectado");
                        break;
                    }
                }
                Ok(n) => {
                    m.rx_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    m.buf().push_rx(&buf[..n]);
                    m.ctx.request_repaint_after(Duration::from_millis(33));
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    m.sys(&format!("Desconectado: {e}"));
                    break;
                }
            }
        }

        m.connected.store(false, Ordering::Relaxed);
        drop(port);
        if !m.cfg().auto_reconnect {
            break;
        }
        // Espera a que el puerto vuelva (p. ej. tras flashear).
        match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            _ => {}
        }
    }
    if m.connected.swap(false, Ordering::Relaxed) {
        m.sys("Desconectado");
    }
    m.ctx.request_repaint();
}

pub fn list_ports() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let desc = match p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let mut d = format!("{:04x}:{:04x}", u.vid, u.pid);
                    if let Some(prod) = u.product {
                        d = format!("{prod} ({d})");
                    }
                    if let Some(sn) = u.serial_number {
                        d.push_str(&format!(" SN {sn}"));
                    }
                    d
                }
                serialport::SerialPortType::PciPort => "PCI".into(),
                serialport::SerialPortType::BluetoothPort => "Bluetooth".into(),
                serialport::SerialPortType::Unknown => String::new(),
            };
            (p.port_name, desc)
        })
        .collect();
    v.sort();
    v
}

/// "01 02 ff" / "0102ff" → bytes.
pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let clean: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ',')
        .collect();
    let clean = clean.replace("0x", "").replace("0X", "");
    if !clean.len().is_multiple_of(2) {
        return Err("número impar de dígitos hex".into());
    }
    (0..clean.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&clean[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}
