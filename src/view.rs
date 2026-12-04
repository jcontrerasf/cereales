//! UI de un monitor (un tile/pestaña): toolbar estilo plugin de VS Code, log virtualizado
//! (solo se dibujan las líneas visibles), vista Hex, filtro y caja de envío.

use std::collections::VecDeque;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, RichText, Stroke, Ui, UiBuilder, Vec2, vec2};

use crate::buffer::{Kind, Line, LogBuffer};
use crate::monitor::{BAUD_RATES, Flow, LineEnding, Monitor, Parity, default_log_dir, parse_hex};

const FONT_SIZE: f32 = 13.0;
const TS_CHARS: usize = 13; // "HH:MM:SS.mmm "

#[derive(Default)]
pub struct PortCache {
    pub ports: Vec<(String, String)>,
    pub refreshed: Option<std::time::Instant>,
}

impl PortCache {
    pub fn refresh(&mut self) {
        self.ports = crate::monitor::list_ports();
        self.refreshed = Some(std::time::Instant::now());
    }
    fn refresh_if_old(&mut self) {
        if self.refreshed.is_none_or(|t| t.elapsed().as_secs() >= 2) {
            self.refresh();
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum ViewMode {
    Text,
    Hex,
}

pub struct Pane {
    pub mon: Arc<Monitor>,
    view: ViewMode,
    show_settings: bool,
    autoscroll: bool,
    scroll_to_end: bool,
    timestamps: bool,
    wrap: bool,
    filter: String,
    filter_cache: FilterCache,
    wrap_cache: WrapCache,
    input: String,
    input_hex: bool,
    history: Vec<String>,
    hist_pos: Option<usize>,
    custom_baud: String,
    status: Option<(String, bool)>,
}

impl Pane {
    pub fn new(mon: Arc<Monitor>) -> Self {
        Self {
            mon,
            view: ViewMode::Text,
            show_settings: false,
            autoscroll: true,
            scroll_to_end: false,
            timestamps: false,
            wrap: true,
            filter: String::new(),
            filter_cache: FilterCache::default(),
            wrap_cache: WrapCache::default(),
            input: String::new(),
            input_hex: false,
            history: Vec::new(),
            hist_pos: None,
            custom_baud: String::new(),
            status: None,
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, ports: &mut PortCache) {
        let mon = Arc::clone(&self.mon);
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        egui::Frame::new().inner_margin(4.0).show(ui, |ui| {
            self.toolbar(ui, &mon, ports);
            if self.show_settings {
                self.settings_row(ui, &mon);
            }
        });
        ui.separator();

        let bottom_h = 2.0 * ui.spacing().interact_size.y + 14.0;
        let avail = ui.available_size();
        let log_size = vec2(avail.x, (avail.y - bottom_h).max(40.0));
        ui.allocate_ui(log_size, |ui| {
            ui.set_min_size(log_size);
            match self.view {
                ViewMode::Text => self.text_view(ui, &mon),
                ViewMode::Hex => self.hex_view(ui, &mon),
            }
        });
        ui.separator();
        self.input_row(ui, &mon);
        self.status_row(ui, &mon);
    }

    fn toolbar(&mut self, ui: &mut Ui, mon: &Arc<Monitor>, ports: &mut PortCache) {
        let cfg = mon.cfg();
        let running = mon.is_running();
        let compact = ui.available_width() < 900.0;
        let label = |ui: &mut Ui, t: &str| {
            if !compact {
                ui.label(t);
            }
        };
        ui.horizontal_wrapped(|ui| {
            label(ui, "Vista");
            egui::ComboBox::from_id_salt(("view", mon.id))
                .width(60.0)
                .selected_text(if self.view == ViewMode::Text { "Text" } else { "Hex" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.view, ViewMode::Text, "Text");
                    ui.selectable_value(&mut self.view, ViewMode::Hex, "Hex");
                });

            label(ui, "Puerto");
            let port_label = if cfg.port.is_empty() {
                "— puerto —".to_string()
            } else {
                std::path::Path::new(&cfg.port)
                    .file_name()
                    .map_or(cfg.port.clone(), |f| f.to_string_lossy().into_owned())
            };
            let r = egui::ComboBox::from_id_salt(("port", mon.id))
                .width(if compact { 90.0 } else { 130.0 })
                .selected_text(port_label)
                .show_ui(ui, |ui| {
                    ports.refresh_if_old();
                    if ports.ports.is_empty() {
                        ui.label("No hay puertos");
                    }
                    for (name, desc) in &ports.ports {
                        let text = if desc.is_empty() { name.clone() } else { format!("{name}  {desc}") };
                        if ui.selectable_label(cfg.port == *name, text).clicked() {
                            let n = name.clone();
                            mon.update_cfg(|c| c.port = n);
                        }
                    }
                });
            if r.response.clicked() {
                ports.refresh();
            }
            r.response.on_hover_text(&cfg.port);
            if ui.small_button("⟳").on_hover_text("Refrescar puertos").clicked() {
                ports.refresh();
            }

            label(ui, "Baud");
            egui::ComboBox::from_id_salt(("baud", mon.id))
                .width(80.0)
                .selected_text(cfg.baud.to_string())
                .show_ui(ui, |ui| {
                    for &b in BAUD_RATES {
                        if ui.selectable_label(cfg.baud == b, b.to_string()).clicked() {
                            mon.update_cfg(|c| c.baud = b);
                        }
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.custom_baud)
                                .hint_text("otro")
                                .desired_width(70.0),
                        );
                        if (ui.button("OK").clicked()
                            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                            && let Ok(b) = self.custom_baud.trim().parse::<u32>()
                        {
                            mon.update_cfg(|c| c.baud = b);
                        }
                    });
                });

            label(ui, "Fin de línea");
            egui::ComboBox::from_id_salt(("le", mon.id))
                .width(60.0)
                .selected_text(cfg.line_ending.label())
                .show_ui(ui, |ui| {
                    for le in LineEnding::ALL {
                        if ui.selectable_label(cfg.line_ending == le, le.label()).clicked() {
                            mon.update_cfg(|c| c.line_ending = le);
                        }
                    }
                });

            let (txt, color) = if running {
                ("■ Detener", Color32::from_rgb(0xb0, 0x3a, 0x3a))
            } else {
                ("▶ Iniciar", Color32::from_rgb(0x2b, 0x6c, 0xd8))
            };
            if ui.add(egui::Button::new(RichText::new(txt).color(Color32::WHITE)).fill(color)).clicked() {
                if running {
                    mon.stop();
                } else {
                    mon.start();
                }
            }

            ui.separator();
            if ui.button("🗑").on_hover_text("Limpiar").clicked() {
                mon.buf().clear();
            }
            if ui.selectable_label(self.autoscroll, "⬇").on_hover_text("Autoscroll").clicked() {
                self.autoscroll = !self.autoscroll;
                self.scroll_to_end = self.autoscroll;
            }
            ui.selectable_value_toggle(&mut self.timestamps, "🕐", "Timestamps");
            ui.selectable_value_toggle(&mut self.wrap, "↩", "Ajuste de línea");
            let mut ar = cfg.auto_reconnect;
            if ui.selectable_value_toggle(&mut ar, "🔄", "Reconectar automáticamente").changed() {
                mon.update_cfg(|c| c.auto_reconnect = ar);
            }
            let rec = mon.recording();
            let rec_txt = if rec.is_some() { RichText::new("⏺").color(Color32::RED) } else { RichText::new("⏺") };
            let hover = match &rec {
                Some(p) => format!("Grabando en {}\nClic para detener", p.display()),
                None => "Grabar log a .txt".into(),
            };
            if ui.selectable_label(rec.is_some(), rec_txt).on_hover_text(hover).clicked() {
                if rec.is_some() {
                    mon.stop_recording();
                } else if let Err(e) = mon.start_recording() {
                    self.status = Some((format!("No se pudo grabar: {e}"), true));
                }
            }
            ui.selectable_value_toggle(&mut self.show_settings, "⚙", "Más opciones");

            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("🔍 filtrar")
                    .desired_width(if compact { 70.0 } else { 120.0 }),
            );
        });
    }

    fn settings_row(&mut self, ui: &mut Ui, mon: &Arc<Monitor>) {
        let cfg = mon.cfg();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Data bits");
                egui::ComboBox::from_id_salt(("db", mon.id))
                    .width(40.0)
                    .selected_text(cfg.data_bits.to_string())
                    .show_ui(ui, |ui| {
                        for b in [5u8, 6, 7, 8] {
                            if ui.selectable_label(cfg.data_bits == b, b.to_string()).clicked() {
                                mon.update_cfg(|c| c.data_bits = b);
                            }
                        }
                    });
                ui.label("Stop bits");
                egui::ComboBox::from_id_salt(("sb", mon.id))
                    .width(40.0)
                    .selected_text(cfg.stop_bits.to_string())
                    .show_ui(ui, |ui| {
                        for b in [1u8, 2] {
                            if ui.selectable_label(cfg.stop_bits == b, b.to_string()).clicked() {
                                mon.update_cfg(|c| c.stop_bits = b);
                            }
                        }
                    });
                ui.label("Paridad");
                egui::ComboBox::from_id_salt(("par", mon.id))
                    .width(60.0)
                    .selected_text(format!("{:?}", cfg.parity))
                    .show_ui(ui, |ui| {
                        for p in [Parity::None, Parity::Odd, Parity::Even] {
                            if ui.selectable_label(cfg.parity == p, format!("{p:?}")).clicked() {
                                mon.update_cfg(|c| c.parity = p);
                            }
                        }
                    });
                ui.label("Flujo");
                egui::ComboBox::from_id_salt(("flow", mon.id))
                    .width(80.0)
                    .selected_text(format!("{:?}", cfg.flow))
                    .show_ui(ui, |ui| {
                        for f in [Flow::None, Flow::Software, Flow::Hardware] {
                            if ui.selectable_label(cfg.flow == f, format!("{f:?}")).clicked() {
                                mon.update_cfg(|c| c.flow = f);
                            }
                        }
                    });
                let mut dtr = cfg.dtr;
                if ui.checkbox(&mut dtr, "DTR").changed() {
                    mon.update_cfg(|c| c.dtr = dtr);
                }
                let mut rts = cfg.rts;
                if ui.checkbox(&mut rts, "RTS").changed() {
                    mon.update_cfg(|c| c.rts = rts);
                }
                if ui.button("↺ Reset").on_hover_text("Pulso RTS (EN) estilo ESP32").clicked()
                    && let Err(e) = mon.reset_device()
                {
                    self.status = Some((e, true));
                }

                ui.separator();
                let dir = cfg.log_dir.clone().unwrap_or_else(default_log_dir);
                if ui
                    .button("📁 Carpeta de logs")
                    .on_hover_text(dir.display().to_string())
                    .clicked()
                {
                    let m = Arc::clone(mon);
                    let dir = dir.clone();
                    std::thread::spawn(move || {
                        if let Some(p) = rfd::FileDialog::new().set_directory(&dir).pick_folder() {
                            m.update_cfg(|c| c.log_dir = Some(p));
                        }
                    });
                }
                if ui.button("📂").on_hover_text("Abrir carpeta de logs").clicked() {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
                }
                if ui.button("💾 Guardar buffer").on_hover_text("Volcar el log visible a .txt").clicked() {
                    self.status = Some(match mon.save_snapshot() {
                        Ok(p) => (format!("Guardado {}", p.display()), false),
                        Err(e) => (e, true),
                    });
                }
                let mut strip = cfg.log_strip_ansi;
                if ui
                    .checkbox(&mut strip, "Grabar sin ANSI")
                    .on_hover_text("Sí: texto limpio con timestamp. No: bytes crudos tal cual llegan")
                    .changed()
                {
                    mon.update_cfg(|c| c.log_strip_ansi = strip);
                }
            });
        });
    }

    fn text_view(&mut self, ui: &mut Ui, mon: &Arc<Monitor>) {
        let font = FontId::monospace(FONT_SIZE);
        let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
        let cw = ui.ctx().fonts_mut(|f| f.glyph_width(&font, 'M'));
        let ts_chars = if self.timestamps { TS_CHARS } else { 0 };
        let filter = self.filter.trim().to_lowercase();

        let buf = mon.buf();
        let filtered = !filter.is_empty();
        if filtered {
            self.filter_cache.sync(&buf, &filter);
        }
        let avail_w = ui.available_width() - 14.0;
        let cols = ((avail_w / cw).floor() as usize).max(20);
        let wrap = self.wrap && !filtered;
        let total_rows = if wrap {
            self.wrap_cache.sync(&buf, cols, ts_chars);
            self.wrap_cache.total_rows()
        } else if filtered {
            self.filter_cache.hits.len() as u64
        } else {
            buf.len() as u64
        };

        let mut sa = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
        sa = sa.auto_shrink([false, false]).stick_to_bottom(self.autoscroll);
        if self.scroll_to_end {
            sa = sa.vertical_scroll_offset(f32::MAX);
            self.scroll_to_end = false;
        }
        let content_w = if wrap {
            avail_w
        } else {
            ((buf.max_chars as usize + ts_chars + 2) as f32 * cw).max(avail_w)
        };
        let theme = Theme::new(ui);

        sa.show_viewport(ui, |ui, vp| {
            let origin = ui.max_rect().min;
            ui.set_width(content_w);
            ui.set_height((total_rows as f32 * row_h).max(ui.available_height()));
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let first_row = (vp.min.y / row_h).floor().max(0.0) as u64;
            let last_row = ((vp.max.y / row_h).ceil() as u64).min(total_rows);
            if first_row >= last_row {
                return;
            }
            let draw = |ui: &mut Ui, line: &Line, row: u64, rows: u64| {
                let job = line_job(line, self.timestamps, &font, &theme, wrap.then_some(cols as f32 * cw));
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let rect = egui::Rect::from_min_size(
                    origin + vec2(0.0, row as f32 * row_h),
                    vec2(content_w, rows as f32 * row_h),
                );
                ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                    ui.add(egui::Label::new(galley).selectable(true).wrap_mode(egui::TextWrapMode::Extend));
                });
            };
            if wrap {
                let wc = &self.wrap_cache;
                let mut li = wc.line_at_row(first_row);
                while li < buf.len() {
                    let row = wc.row_of(li);
                    if row >= last_row {
                        break;
                    }
                    draw(ui, buf.by_index(li), row, wc.rows_of(li));
                    li += 1;
                }
            } else if filtered {
                for r in first_row..last_row {
                    if let Some(l) = buf.get(self.filter_cache.hits[r as usize]) {
                        draw(ui, l, r, 1);
                    }
                }
            } else {
                for r in first_row..last_row {
                    draw(ui, buf.by_index(r as usize), r, 1);
                }
            }
        });
    }

    fn hex_view(&mut self, ui: &mut Ui, mon: &Arc<Monitor>) {
        let font = FontId::monospace(FONT_SIZE);
        let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font));
        let buf = mon.buf();
        let raw = buf.raw();
        let base = buf.raw_first();
        let total_rows = raw.len().div_ceil(16);
        let theme = Theme::new(ui);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(self.autoscroll)
            .show_rows(ui, row_h, total_rows, |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for r in range {
                    let start = r * 16;
                    let end = (start + 16).min(raw.len());
                    let mut hex = String::with_capacity(16 * 3);
                    let mut asc = String::with_capacity(16);
                    for &b in raw.range(start..end) {
                        hex.push_str(&format!("{b:02x} "));
                        asc.push(if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' });
                    }
                    let mut job = LayoutJob::default();
                    let f = |c| TextFormat::simple(font.clone(), c);
                    job.append(&format!("{:08x}  ", base + start as u64), 0.0, f(theme.dim));
                    job.append(&format!("{hex:<48} "), 0.0, f(theme.text));
                    job.append(&asc, 0.0, f(theme.tx));
                    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                }
            });
    }

    fn input_row(&mut self, ui: &mut Ui, mon: &Arc<Monitor>) {
        ui.horizontal(|ui| {
            ui.selectable_value_toggle(&mut self.input_hex, "HEX", "Enviar como bytes hex (ej: 01 02 ff)");
            let w = ui.available_width() - 70.0;
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .font(egui::TextStyle::Monospace)
                    .hint_text(if self.input_hex { "01 02 ff…" } else { "Mensaje a enviar (Enter)" })
                    .desired_width(w),
            );
            if r.has_focus() && !self.history.is_empty() {
                let (up, down) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
                if up {
                    let p = self.hist_pos.map_or(self.history.len() - 1, |p| p.saturating_sub(1));
                    self.hist_pos = Some(p);
                    self.input = self.history[p].clone();
                } else if down && let Some(p) = self.hist_pos {
                    if p + 1 < self.history.len() {
                        self.hist_pos = Some(p + 1);
                        self.input = self.history[p + 1].clone();
                    } else {
                        self.hist_pos = None;
                        self.input.clear();
                    }
                }
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Enviar").clicked() || enter) && !self.input.is_empty() {
                let le = mon.cfg().line_ending;
                let res = if self.input_hex {
                    parse_hex(&self.input).and_then(|b| mon.send(&b, &format!("[hex] {}", self.input)))
                } else {
                    let mut b = self.input.as_bytes().to_vec();
                    b.extend_from_slice(le.bytes());
                    mon.send(&b, &self.input)
                };
                match res {
                    Ok(()) => {
                        if self.history.last() != Some(&self.input) {
                            self.history.push(self.input.clone());
                        }
                        self.hist_pos = None;
                        self.input.clear();
                        self.status = None;
                    }
                    Err(e) => self.status = Some((e, true)),
                }
                r.request_focus();
            }
        });
    }

    fn status_row(&mut self, ui: &mut Ui, mon: &Arc<Monitor>) {
        let cfg = mon.cfg();
        ui.horizontal(|ui| {
            let (dot, color, txt) = if mon.is_connected() {
                ("⏺", Color32::from_rgb(0x5c, 0xc8, 0x5c), "conectado")
            } else if mon.is_running() {
                ("⏺", Color32::from_rgb(0xd7, 0xba, 0x48), "esperando puerto")
            } else {
                ("⏺", Color32::GRAY, "detenido")
            };
            ui.label(RichText::new(dot).color(color));
            let (lines, first) = {
                let b = mon.buf();
                (b.len(), b.first_no())
            };
            ui.label(
                RichText::new(format!(
                    "{txt} · {} @ {} {}{}{} · {lines} líneas (desde #{first}) · RX {} · TX {}",
                    std::path::Path::new(&cfg.port).file_name().map_or("—".into(), |f| f.to_string_lossy()),
                    cfg.baud,
                    cfg.data_bits,
                    match cfg.parity {
                        Parity::None => 'N',
                        Parity::Odd => 'O',
                        Parity::Even => 'E',
                    },
                    cfg.stop_bits,
                    human_bytes(mon.rx_bytes.load(std::sync::atomic::Ordering::Relaxed)),
                    human_bytes(mon.tx_bytes.load(std::sync::atomic::Ordering::Relaxed)),
                ))
                .small()
                .weak(),
            );
            if let Some((msg, err)) = &self.status {
                let c = if *err { Color32::from_rgb(0xe0, 0x5a, 0x5a) } else { ui.visuals().weak_text_color() };
                ui.label(RichText::new(msg).small().color(c));
            }
        });
    }
}

trait ToggleExt {
    fn selectable_value_toggle(&mut self, v: &mut bool, icon: &str, hover: &str) -> egui::Response;
}

impl ToggleExt for Ui {
    fn selectable_value_toggle(&mut self, v: &mut bool, icon: &str, hover: &str) -> egui::Response {
        let mut r = self.selectable_label(*v, icon).on_hover_text(hover);
        if r.clicked() {
            *v = !*v;
            r.mark_changed();
        }
        r
    }
}

fn human_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

struct Theme {
    text: Color32,
    dim: Color32,
    tx: Color32,
    sys: Color32,
}

impl Theme {
    fn new(ui: &Ui) -> Self {
        let dark = ui.visuals().dark_mode;
        Self {
            text: ui.visuals().text_color(),
            dim: ui.visuals().weak_text_color(),
            tx: if dark { Color32::from_rgb(0x6f, 0xc8, 0xf0) } else { Color32::from_rgb(0x10, 0x60, 0xa0) },
            sys: if dark { Color32::from_rgb(0xd7, 0xba, 0x48) } else { Color32::from_rgb(0x90, 0x70, 0x00) },
        }
    }
}

fn line_job(line: &Line, ts: bool, font: &FontId, th: &Theme, wrap_w: Option<f32>) -> LayoutJob {
    let mut job = LayoutJob::default();
    let base = match line.kind {
        Kind::Rx => th.text,
        Kind::Tx => th.tx,
        Kind::Sys => th.sys,
    };
    if ts {
        job.append(&format!("{} ", line.fmt_ts()), 0.0, TextFormat::simple(font.clone(), th.dim));
    }
    let plain = TextFormat { italics: line.kind == Kind::Sys, ..TextFormat::simple(font.clone(), base) };
    let t = &line.text;
    let mut pos = 0usize;
    for s in &line.spans {
        let (a, b) = (s.start as usize, s.end as usize);
        if a > pos {
            job.append(&t[pos..a], 0.0, plain.clone());
        }
        let st = s.style;
        let mut fg = st.fg.unwrap_or(base);
        let mut bg = st.bg.unwrap_or(Color32::TRANSPARENT);
        if st.inverse {
            std::mem::swap(&mut fg, &mut bg);
            if fg == Color32::TRANSPARENT {
                fg = Color32::BLACK;
            }
        }
        if st.dim {
            fg = fg.gamma_multiply(0.6);
        }
        let fmt = TextFormat {
            font_id: font.clone(),
            color: fg,
            background: bg,
            italics: st.italic,
            underline: if st.underline { Stroke::new(1.0, fg) } else { Stroke::NONE },
            ..Default::default()
        };
        job.append(&t[a..b], 0.0, fmt);
        pos = b;
    }
    if pos < t.len() {
        job.append(&t[pos..], 0.0, plain);
    }
    if t.is_empty() && !ts {
        job.append(" ", 0.0, TextFormat::simple(font.clone(), base));
    }
    match wrap_w {
        Some(w) => {
            job.wrap.max_width = w;
            job.wrap.break_anywhere = true;
        }
        None => job.wrap.max_width = f32::INFINITY,
    }
    job
}

/// Índice de líneas que coinciden con el filtro, actualizado incrementalmente.
#[derive(Default)]
struct FilterCache {
    filter: String,
    scanned_to: u64,
    hits: Vec<u64>,
}

impl FilterCache {
    fn sync(&mut self, buf: &LogBuffer, filter: &str) {
        if self.filter != filter || self.scanned_to < buf.first_no() || self.scanned_to > buf.end_no() {
            self.filter = filter.to_string();
            self.scanned_to = buf.first_no();
            self.hits.clear();
        }
        let drop = self.hits.partition_point(|&n| n < buf.first_no());
        self.hits.drain(..drop);
        let end = buf.complete_end_no();
        for n in self.scanned_to..end {
            if let Some(l) = buf.get(n)
                && l.text.to_lowercase().contains(filter)
            {
                self.hits.push(n);
            }
        }
        self.scanned_to = self.scanned_to.max(end);
    }
}

/// Filas visuales acumuladas por línea en modo ajuste de línea (fuente monoespaciada:
/// filas = ceil(chars / columnas)). Se actualiza incrementalmente.
#[derive(Default)]
struct WrapCache {
    cols: usize,
    ts: usize,
    epoch: u64,
    start_no: u64,
    base: u64,
    cum: VecDeque<u64>,
}

impl WrapCache {
    fn rows_for(&self, l: &Line) -> u64 {
        let n = l.chars as usize + self.ts;
        n.div_ceil(self.cols).max(1) as u64
    }

    fn sync(&mut self, buf: &LogBuffer, cols: usize, ts: usize) {
        if cols != self.cols || ts != self.ts || buf.layout_epoch != self.epoch || buf.first_no() < self.start_no {
            self.cols = cols;
            self.ts = ts;
            self.epoch = buf.layout_epoch;
            self.cum.clear();
            self.base = 0;
            self.start_no = buf.first_no();
        }
        while self.start_no < buf.first_no() {
            match self.cum.pop_front() {
                Some(c) => {
                    self.base = c;
                    self.start_no += 1;
                }
                None => {
                    self.start_no = buf.first_no();
                    self.base = 0;
                }
            }
        }
        // La última línea puede haber crecido (línea abierta).
        let keep = self.cum.len().min(buf.len()).saturating_sub(1);
        self.cum.truncate(keep);
        let mut acc = self.cum.back().copied().unwrap_or(self.base);
        for i in self.cum.len()..buf.len() {
            acc += self.rows_for(buf.by_index(i));
            self.cum.push_back(acc);
        }
    }

    fn total_rows(&self) -> u64 {
        self.cum.back().map_or(0, |c| c - self.base)
    }

    fn row_of(&self, i: usize) -> u64 {
        if i == 0 { 0 } else { self.cum[i - 1] - self.base }
    }

    fn rows_of(&self, i: usize) -> u64 {
        self.cum[i] - self.base - self.row_of(i)
    }

    fn line_at_row(&self, r: u64) -> usize {
        self.cum.partition_point(|&c| c - self.base <= r)
    }
}
