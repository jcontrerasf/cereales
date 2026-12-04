//! Buffer de líneas de un monitor: parsea ANSI (vte) al recibir, guarda spans de estilo,
//! mantiene un anillo de bytes crudos para la vista Hex y escribe al archivo de log.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::Instant;

use chrono::{DateTime, Local};
use egui::Color32;

pub const DEFAULT_LINE_CAP: usize = 200_000;
const RAW_CAP: usize = 1 << 20; // 1 MiB para la vista Hex
const TAB_WIDTH: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Recibido del dispositivo.
    Rx,
    /// Enviado por el usuario o por Claude.
    Tx,
    /// Mensajes del propio monitor (conexión, errores...).
    Sys,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Style {
    pub fg: Option<Color32>,
    pub bg: Option<Color32>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[derive(Clone, Debug)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub style: Style,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub ts: DateTime<Local>,
    pub kind: Kind,
    /// Texto ya sin secuencias ANSI.
    pub text: String,
    /// Tramos con estilo no por defecto (byte offsets en `text`).
    pub spans: Vec<Span>,
    pub chars: u32,
}

impl Line {
    fn new(kind: Kind) -> Self {
        Self {
            ts: Local::now(),
            kind,
            text: String::new(),
            spans: Vec::new(),
            chars: 0,
        }
    }

    fn push_char(&mut self, c: char, style: Style) {
        let start = self.text.len() as u32;
        self.text.push(c);
        self.chars += 1;
        let end = self.text.len() as u32;
        if style == Style::default() {
            return;
        }
        match self.spans.last_mut() {
            Some(last) if last.style == style && last.end == start => last.end = end,
            _ => self.spans.push(Span { start, end, style }),
        }
    }

    pub fn fmt_ts(&self) -> String {
        self.ts.format("%H:%M:%S%.3f").to_string()
    }
}

/// Grabación continua a archivo.
pub struct LogSink {
    pub path: PathBuf,
    w: BufWriter<File>,
    /// true: texto sin ANSI con timestamp; false: bytes crudos tal cual llegan.
    pub strip: bool,
    last_flush: Instant,
}

impl LogSink {
    pub fn create(path: PathBuf, strip: bool) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let f = File::options().create(true).append(true).open(&path)?;
        Ok(Self {
            path,
            w: BufWriter::with_capacity(64 * 1024, f),
            strip,
            last_flush: Instant::now(),
        })
    }

    fn write_line(&mut self, line: &Line) {
        let tag = match line.kind {
            Kind::Rx => "",
            Kind::Tx => "TX ",
            Kind::Sys => "## ",
        };
        let _ = writeln!(self.w, "[{}] {}{}", line.fmt_ts(), tag, line.text);
        self.maybe_flush();
    }

    fn write_raw(&mut self, bytes: &[u8]) {
        let _ = self.w.write_all(bytes);
        self.maybe_flush();
    }

    fn maybe_flush(&mut self) {
        if self.last_flush.elapsed().as_millis() > 500 {
            let _ = self.w.flush();
            self.last_flush = Instant::now();
        }
    }

    pub fn flush(&mut self) {
        let _ = self.w.flush();
    }
}

pub struct LogBuffer {
    lines: VecDeque<Line>,
    /// Número global de `lines[0]` (crece siempre, nunca se reutiliza).
    first_no: u64,
    /// La última línea Rx aún no recibió '\n'.
    open: bool,
    cap: usize,
    raw: VecDeque<u8>,
    raw_first: u64,
    /// Cambia con cada modificación; las vistas lo usan para invalidar cachés.
    pub generation: u64,
    pub max_chars: u32,
    /// Se incrementa cuando se inserta una línea en medio (antes de la línea abierta).
    pub layout_epoch: u64,
    pub sink: Option<LogSink>,
    style: Style,
    parser: vte::Parser,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_LINE_CAP)
    }
}

impl LogBuffer {
    pub fn new(cap: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            first_no: 0,
            open: false,
            cap,
            raw: VecDeque::new(),
            raw_first: 0,
            generation: 0,
            max_chars: 0,
            layout_epoch: 0,
            sink: None,
            style: Style::default(),
            parser: vte::Parser::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn first_no(&self) -> u64 {
        self.first_no
    }

    /// Número global siguiente a la última línea (incluye la abierta).
    pub fn end_no(&self) -> u64 {
        self.first_no + self.lines.len() as u64
    }

    /// Número global siguiente a la última línea completa.
    pub fn complete_end_no(&self) -> u64 {
        self.end_no() - self.open as u64
    }

    pub fn get(&self, no: u64) -> Option<&Line> {
        no.checked_sub(self.first_no)
            .and_then(|i| self.lines.get(i as usize))
    }

    pub fn by_index(&self, i: usize) -> &Line {
        &self.lines[i]
    }

    pub fn raw(&self) -> &VecDeque<u8> {
        &self.raw
    }

    pub fn raw_first(&self) -> u64 {
        self.raw_first
    }

    pub fn clear(&mut self) {
        self.first_no += self.lines.len() as u64;
        self.lines.clear();
        self.open = false;
        self.raw_first += self.raw.len() as u64;
        self.raw.clear();
        self.max_chars = 0;
        self.generation += 1;
    }

    /// Bytes recibidos del puerto.
    pub fn push_rx(&mut self, bytes: &[u8]) {
        if let Some(s) = self.sink.as_mut().filter(|s| !s.strip) {
            s.write_raw(bytes);
        }
        self.raw.extend(bytes);
        let over = self.raw.len().saturating_sub(RAW_CAP);
        if over > 0 {
            self.raw.drain(..over);
            self.raw_first += over as u64;
        }
        let mut parser = std::mem::replace(&mut self.parser, vte::Parser::new());
        parser.advance(self, bytes);
        self.parser = parser;
        self.generation += 1;
    }

    /// Línea completa propia (TX o mensaje del sistema). Se inserta antes de la línea Rx
    /// abierta para no cortarla.
    pub fn push_line(&mut self, kind: Kind, text: &str) {
        let mut line = Line::new(kind);
        let style = Style::default();
        for c in text.chars().filter(|c| *c != '\n' && *c != '\r') {
            line.push_char(c, style);
        }
        if let Some(s) = self.sink.as_mut() {
            if s.strip {
                s.write_line(&line);
            } else {
                let tag = if kind == Kind::Tx { "TX" } else { "##" };
                s.write_raw(format!("\n[{} {}] {}\n", line.fmt_ts(), tag, line.text).as_bytes());
            }
        }
        self.max_chars = self.max_chars.max(line.chars);
        if self.open {
            let at = self.lines.len() - 1;
            self.lines.insert(at, line);
            self.layout_epoch += 1;
        } else {
            self.lines.push_back(line);
        }
        self.enforce_cap();
        self.generation += 1;
    }

    fn enforce_cap(&mut self) {
        while self.lines.len() > self.cap {
            self.lines.pop_front();
            self.first_no += 1;
        }
    }

    fn open_line(&mut self) -> &mut Line {
        if !self.open {
            self.lines.push_back(Line::new(Kind::Rx));
            self.open = true;
            self.enforce_cap();
        }
        self.lines.back_mut().unwrap()
    }

    fn rx_char(&mut self, c: char) {
        let style = self.style;
        let line = self.open_line();
        line.push_char(c, style);
        let n = line.chars;
        self.max_chars = self.max_chars.max(n);
    }

    fn end_line(&mut self) {
        self.open_line();
        self.open = false;
        if let Some(s) = self.sink.as_mut().filter(|s| s.strip) {
            s.write_line(self.lines.back().unwrap());
        }
    }

    fn sgr(&mut self, params: &vte::Params) {
        let mut it = params.iter().map(|p| p.first().copied().unwrap_or(0));
        let mut any = false;
        while let Some(p) = it.next() {
            any = true;
            let s = &mut self.style;
            match p {
                0 => *s = Style::default(),
                1 => s.bold = true,
                2 => s.dim = true,
                3 => s.italic = true,
                4 => s.underline = true,
                7 => s.inverse = true,
                22 => {
                    s.bold = false;
                    s.dim = false
                }
                23 => s.italic = false,
                24 => s.underline = false,
                27 => s.inverse = false,
                30..=37 => s.fg = Some(ansi16((p - 30) as u8, s.bold)),
                39 => s.fg = None,
                40..=47 => s.bg = Some(ansi16((p - 40) as u8, false)),
                49 => s.bg = None,
                90..=97 => s.fg = Some(ansi16((p - 90 + 8) as u8, false)),
                100..=107 => s.bg = Some(ansi16((p - 100 + 8) as u8, false)),
                38 | 48 => {
                    let color = match it.next() {
                        Some(5) => it.next().map(|n| ansi256(n as u8)),
                        Some(2) => {
                            let (r, g, b) = (it.next(), it.next(), it.next());
                            Some(Color32::from_rgb(
                                r.unwrap_or(0) as u8,
                                g.unwrap_or(0) as u8,
                                b.unwrap_or(0) as u8,
                            ))
                        }
                        _ => None,
                    };
                    if p == 38 {
                        s.fg = color;
                    } else {
                        s.bg = color;
                    }
                }
                _ => {}
            }
        }
        if !any {
            self.style = Style::default();
        }
    }
}

impl vte::Perform for LogBuffer {
    fn print(&mut self, c: char) {
        self.rx_char(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.end_line(),
            b'\t' => {
                let col = self.open_line().chars;
                for _ in 0..(TAB_WIDTH - col % TAB_WIDTH) {
                    self.rx_char(' ');
                }
            }
            // '\r', BEL, backspace y demás controles se ignoran.
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, _inter: &[u8], _ignore: bool, action: char) {
        if action == 'm' {
            self.sgr(params);
        }
    }
}

const ANSI_BASE: [(u8, u8, u8); 16] = [
    (0x3b, 0x3b, 0x3b),
    (0xe0, 0x5a, 0x5a),
    (0x6c, 0xc6, 0x4b),
    (0xd7, 0xba, 0x48),
    (0x4f, 0x8f, 0xe8),
    (0xc6, 0x78, 0xdd),
    (0x3f, 0xbf, 0xbf),
    (0xd0, 0xd0, 0xd0),
    (0x80, 0x80, 0x80),
    (0xff, 0x7a, 0x7a),
    (0x8f, 0xe3, 0x6f),
    (0xf5, 0xdc, 0x6a),
    (0x7a, 0xb0, 0xff),
    (0xe0, 0x9c, 0xf5),
    (0x6f, 0xe0, 0xe0),
    (0xff, 0xff, 0xff),
];

fn ansi16(i: u8, bright: bool) -> Color32 {
    let i = if bright && i < 8 { i + 8 } else { i } as usize;
    let (r, g, b) = ANSI_BASE[i.min(15)];
    Color32::from_rgb(r, g, b)
}

fn ansi256(n: u8) -> Color32 {
    match n {
        0..=15 => ansi16(n, false),
        16..=231 => {
            let n = n - 16;
            let lv = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(lv(n / 36), lv((n / 6) % 6), lv(n % 6))
        }
        _ => {
            let v = 8 + (n - 232) * 10;
            Color32::from_rgb(v, v, v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_and_lines() {
        let mut b = LogBuffer::new(10);
        b.push_rx(b"\x1b[0;32mI (123) ok\x1b[0m\r\nparcial");
        assert_eq!(b.len(), 2);
        assert_eq!(b.complete_end_no(), 1);
        let l = b.by_index(0);
        assert_eq!(l.text, "I (123) ok");
        assert_eq!(l.spans.len(), 1);
        assert_eq!(l.spans[0].style.fg, Some(ansi16(2, false)));
        b.push_line(Kind::Tx, "hola");
        assert_eq!(b.by_index(1).text, "hola");
        assert_eq!(b.by_index(2).text, "parcial");
        b.push_rx(b" fin\n");
        assert_eq!(b.by_index(2).text, "parcial fin");
        assert_eq!(b.complete_end_no(), 3);
    }

    #[test]
    fn utf8_split_and_cap() {
        let mut b = LogBuffer::new(3);
        let s = "año\n".as_bytes();
        b.push_rx(&s[..2]);
        b.push_rx(&s[2..]);
        assert_eq!(b.by_index(0).text, "año");
        for i in 0..5 {
            b.push_rx(format!("l{i}\n").as_bytes());
        }
        assert_eq!(b.len(), 3);
        assert_eq!(b.first_no(), 3);
        assert_eq!(b.get(5).unwrap().text, "l4");
    }
}
