//! UI de un monitor (un tile/pestaña): toolbar estilo plugin de VS Code, log virtualizado
//! (solo se dibujan las líneas visibles), vista Hex, filtro y caja de envío.

use std::collections::VecDeque;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, RichText, Stroke, Ui, UiBuilder, Vec2, vec2};

use crate::buffer::{Kind, Line, LogBuffer};
use crate::monitor::{BAUD_RATES, Flow, LineEnding, Monitor, Parity, default_log_dir, parse_hex};
use crate::theme::{self, icon};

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
    filter_open: bool,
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
            filter_open: false,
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
        let outer = egui::Frame::new().inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 8,
            bottom: 6,
        });
        outer.show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            theme::card(theme::SURFACE).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.toolbar(ui, &mon, ports);
                if self.show_settings {
                    ui.add_space(2.0);
                    self.settings_row(ui, &mon);
                }
            });

            let bottom_h = 36.0 + 6.0 + 20.0 + 6.0;
            let avail = ui.available_size();
            let log_size = vec2(avail.x, (avail.y - bottom_h).max(40.0));
            ui.allocate_ui(log_size, |ui| {
                egui::Frame::new()
                    .fill(theme::LOG_BG)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(theme::RADIUS + 2)
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 4,
                        top: 6,
                        bottom: 4,
                    })
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        match self.view {
                            ViewMode::Text => self.text_view(ui, &mon),
                            ViewMode::Hex => self.hex_view(ui, &mon),
                        }
                    });
            });
            self.input_row(ui, &mon);
            self.status_row(ui, &mon);
        });
    }

    fn toolbar(&mut self, ui: &mut Ui, mon: &Arc<Monitor>, ports: &mut PortCache) {
        let cfg = mon.cfg();
        let running = mon.is_running();
        let narrow = ui.available_width() < 820.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // --- conexión ---
            let port_label = if cfg.port.is_empty() {
                "Elegir puerto".to_string()
            } else {
                std::path::Path::new(&cfg.port)
                    .file_name()
                    .map_or(cfg.port.clone(), |f| f.to_string_lossy().into_owned())
            };
            let r = egui::ComboBox::from_id_salt(("port", mon.id))
                .width(if narrow { 92.0 } else { 130.0 })
                .selected_text(format!("{}  {port_label}", icon::USB))
                .show_ui(ui, |ui| {
                    ports.refresh_if_old();
                    if ports.ports.is_empty() {
                        ui.label(RichText::new("No hay puertos").color(theme::MUTED));
                    }
                    for (name, desc) in &ports.ports {
                        let mut job = LayoutJob::default();
                        job.append(
                            name,
                            0.0,
                            TextFormat::simple(FontId::proportional(13.5), theme::TEXT),
                        );
                        if !desc.is_empty() {
                            job.append(
                                &format!("   {desc}"),
                                0.0,
                                TextFormat::simple(FontId::proportional(11.5), theme::MUTED),
                            );
                        }
                        if ui.selectable_label(cfg.port == *name, job).clicked() {
                            let n = name.clone();
                            mon.update_cfg(|c| c.port = n);
                        }
                    }
                });
            if r.response.clicked() {
                ports.refresh();
            }
            r.response.on_hover_text(if cfg.port.is_empty() {
                "Puerto serie"
            } else {
                &cfg.port
            });
            if theme::icon_btn(ui, icon::ARROW_CLOCKWISE, "Refrescar puertos").clicked() {
                ports.refresh();
            }

            egui::ComboBox::from_id_salt(("baud", mon.id))
                .width(86.0)
                .selected_text(format!("{}  {}", icon::WAVE_SINE, cfg.baud))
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
                                .hint_text("otro…")
                                .desired_width(70.0),
                        );
                        if (ui.button(icon::CHECK).clicked()
                            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                            && let Ok(b) = self.custom_baud.trim().parse::<u32>()
                        {
                            mon.update_cfg(|c| c.baud = b);
                        }
                    });
                })
                .response
                .on_hover_text("Baud rate (cambia sin desconectar)");

            if !narrow {
                egui::ComboBox::from_id_salt(("le", mon.id))
                    .width(58.0)
                    .selected_text(format!(
                        "{}  {}",
                        icon::ARROW_ELBOW_DOWN_LEFT,
                        cfg.line_ending.label()
                    ))
                    .show_ui(ui, |ui| {
                        for le in LineEnding::ALL {
                            if ui
                                .selectable_label(cfg.line_ending == le, le.label())
                                .clicked()
                            {
                                mon.update_cfg(|c| c.line_ending = le);
                            }
                        }
                    })
                    .response
                    .on_hover_text("Fin de línea al enviar");
            }

            let clicked = if running {
                theme::solid_btn(
                    ui,
                    icon::STOP,
                    if narrow { "" } else { "Detener" },
                    Color32::from_rgb(0xc2, 0x41, 0x41),
                )
            } else {
                theme::solid_btn(
                    ui,
                    icon::PLAY,
                    if narrow { "" } else { "Iniciar" },
                    theme::ACCENT,
                )
            }
            .on_hover_text(if running { "Desconectar" } else { "Conectar" })
            .clicked();
            if clicked {
                if running {
                    mon.stop();
                } else {
                    mon.start();
                }
            }

            theme::vsep(ui);

            // --- vista ---
            theme::segmented(
                ui,
                &mut self.view,
                &[
                    (ViewMode::Text, icon::TEXT_T, "Texto"),
                    (ViewMode::Hex, icon::BINARY, "Hex"),
                ],
            );
            if theme::icon_toggle(
                ui,
                &mut self.autoscroll,
                icon::ARROW_LINE_DOWN,
                "Autoscroll",
            )
            .changed()
            {
                self.scroll_to_end = self.autoscroll;
            }
            let rec = mon.recording();
            let hover = match &rec {
                Some(p) => format!("Grabando en {}\nClic para detener", p.display()),
                None => "Grabar log a .txt".into(),
            };
            if theme::icon_toggle_color(ui, rec.is_some(), icon::RECORD, &hover, theme::RED)
                .clicked()
            {
                if rec.is_some() {
                    mon.stop_recording();
                } else if let Err(e) = mon.start_recording() {
                    self.status = Some((format!("No se pudo grabar: {e}"), true));
                }
            }
            let mut ar = cfg.auto_reconnect;
            if narrow {
                ui.menu_button(
                    RichText::new(icon::DOTS_THREE_VERTICAL)
                        .size(16.0)
                        .color(theme::MUTED),
                    |ui| {
                        ui.checkbox(&mut self.timestamps, format!("{}  Timestamps", icon::CLOCK));
                        ui.checkbox(
                            &mut self.wrap,
                            format!("{}  Ajuste de línea", icon::TEXT_INDENT),
                        );
                        if ui
                            .checkbox(
                                &mut ar,
                                format!("{}  Reconectar solo", icon::ARROWS_CLOCKWISE),
                            )
                            .changed()
                        {
                            mon.update_cfg(|c| c.auto_reconnect = ar);
                        }
                        ui.checkbox(
                            &mut self.show_settings,
                            format!("{}  Más opciones", icon::SLIDERS_HORIZONTAL),
                        );
                        ui.separator();
                        ui.menu_button(
                            format!(
                                "{}  Fin de línea: {}",
                                icon::ARROW_ELBOW_DOWN_LEFT,
                                cfg.line_ending.label()
                            ),
                            |ui| {
                                for le in LineEnding::ALL {
                                    if ui
                                        .selectable_label(cfg.line_ending == le, le.label())
                                        .clicked()
                                    {
                                        mon.update_cfg(|c| c.line_ending = le);
                                    }
                                }
                            },
                        );
                        if ui.button(format!("{}  Limpiar", icon::TRASH)).clicked() {
                            mon.buf().clear();
                            ui.close();
                        }
                    },
                )
                .response
                .on_hover_text("Más");
            } else {
                theme::icon_toggle(ui, &mut self.timestamps, icon::CLOCK, "Timestamps");
                theme::icon_toggle(ui, &mut self.wrap, icon::TEXT_INDENT, "Ajuste de línea");
                if theme::icon_toggle(
                    ui,
                    &mut ar,
                    icon::ARROWS_CLOCKWISE,
                    "Reconectar automáticamente",
                )
                .changed()
                {
                    mon.update_cfg(|c| c.auto_reconnect = ar);
                }
                if theme::icon_btn(ui, icon::TRASH, "Limpiar").clicked() {
                    mon.buf().clear();
                }
                theme::icon_toggle(
                    ui,
                    &mut self.show_settings,
                    icon::SLIDERS_HORIZONTAL,
                    "Más opciones",
                );
                theme::vsep(ui);
            }

            // --- filtro (en paneles angostos se abre desde la lupa) ---
            let active = !self.filter.is_empty();
            if narrow && !self.filter_open && !active {
                if theme::icon_btn(ui, icon::MAGNIFYING_GLASS, "Filtrar").clicked() {
                    self.filter_open = true;
                }
                return;
            }
            egui::Frame::new()
                .fill(theme::SURFACE2)
                .corner_radius(theme::RADIUS)
                .inner_margin(egui::Margin::symmetric(8, 0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(icon::MAGNIFYING_GLASS).color(if active {
                        theme::ACCENT
                    } else {
                        theme::MUTED
                    }));
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .frame(egui::Frame::NONE)
                            .hint_text("Filtrar")
                            .desired_width(if narrow { 80.0 } else { 120.0 })
                            .margin(egui::Margin::symmetric(0, 6))
                            .align(egui::Align2::LEFT_CENTER),
                    );
                    if self.filter_open && narrow {
                        if !r.has_focus()
                            && !r.lost_focus()
                            && self.filter.is_empty()
                            && !r.hovered()
                        {
                            r.request_focus();
                        }
                        if r.lost_focus() && self.filter.is_empty() {
                            self.filter_open = false;
                        }
                    }
                    if active && theme::icon_btn(ui, icon::X, "Quitar filtro").clicked() {
                        self.filter.clear();
                        self.filter_open = false;
                    }
                });
        });
    }

    fn settings_row(&mut self, ui: &mut Ui, mon: &Arc<Monitor>) {
        let cfg = mon.cfg();
        let section = |ui: &mut Ui, t: &str| {
            ui.label(RichText::new(t).small().color(theme::MUTED));
        };
        theme::card(theme::SURFACE2.gamma_multiply(0.6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                section(ui, "FORMATO");
                let combo =
                    |ui: &mut Ui, id: &str, w: f32, text: String, add: &mut dyn FnMut(&mut Ui)| {
                        egui::ComboBox::from_id_salt((id, mon.id))
                            .width(w)
                            .selected_text(text)
                            .show_ui(ui, |ui| add(ui));
                    };
                combo(
                    ui,
                    "db",
                    48.0,
                    format!("{} bits", cfg.data_bits),
                    &mut |ui| {
                        for b in [5u8, 6, 7, 8] {
                            if ui
                                .selectable_label(cfg.data_bits == b, format!("{b} bits"))
                                .clicked()
                            {
                                mon.update_cfg(|c| c.data_bits = b);
                            }
                        }
                    },
                );
                combo(ui, "par", 60.0, format!("{:?}", cfg.parity), &mut |ui| {
                    for p in [Parity::None, Parity::Odd, Parity::Even] {
                        if ui
                            .selectable_label(cfg.parity == p, format!("{p:?}"))
                            .clicked()
                        {
                            mon.update_cfg(|c| c.parity = p);
                        }
                    }
                });
                combo(
                    ui,
                    "sb",
                    60.0,
                    format!("{} stop", cfg.stop_bits),
                    &mut |ui| {
                        for b in [1u8, 2] {
                            if ui
                                .selectable_label(cfg.stop_bits == b, format!("{b} stop"))
                                .clicked()
                            {
                                mon.update_cfg(|c| c.stop_bits = b);
                            }
                        }
                    },
                );
                combo(
                    ui,
                    "flow",
                    80.0,
                    format!("Flujo: {:?}", cfg.flow),
                    &mut |ui| {
                        for f in [Flow::None, Flow::Software, Flow::Hardware] {
                            if ui
                                .selectable_label(cfg.flow == f, format!("{f:?}"))
                                .clicked()
                            {
                                mon.update_cfg(|c| c.flow = f);
                            }
                        }
                    },
                );

                theme::vsep(ui);
                section(ui, "LÍNEAS");
                let mut dtr = cfg.dtr;
                if ui.checkbox(&mut dtr, "DTR").changed() {
                    mon.update_cfg(|c| c.dtr = dtr);
                }
                let mut rts = cfg.rts;
                if ui.checkbox(&mut rts, "RTS").changed() {
                    mon.update_cfg(|c| c.rts = rts);
                }
                if ui
                    .button(format!("{}  Reset", icon::POWER))
                    .on_hover_text("Pulso RTS (EN) estilo ESP32")
                    .clicked()
                    && let Err(e) = mon.reset_device()
                {
                    self.status = Some((e, true));
                }

                theme::vsep(ui);
                section(ui, "LOGS");
                let dir = cfg.log_dir.clone().unwrap_or_else(default_log_dir);
                if ui
                    .button(format!("{}  Carpeta", icon::FOLDER_SIMPLE))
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
                if theme::icon_btn(ui, icon::FOLDER_OPEN, "Abrir carpeta de logs").clicked() {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
                }
                if theme::icon_btn(ui, icon::FLOPPY_DISK, "Guardar el buffer visible a .txt")
                    .clicked()
                {
                    self.status = Some(match mon.save_snapshot() {
                        Ok(p) => (format!("Guardado {}", p.display()), false),
                        Err(e) => (e, true),
                    });
                }
                let mut strip = cfg.log_strip_ansi;
                if ui
                    .checkbox(&mut strip, "Sin ANSI")
                    .on_hover_text(
                        "Sí: texto limpio con timestamp. No: bytes crudos tal cual llegan",
                    )
                    .changed()
                {
                    mon.update_cfg(|c| c.log_strip_ansi = strip);
                }
                let mut auto = cfg.log_auto;
                if ui
                    .checkbox(&mut auto, "Grabar siempre")
                    .on_hover_text("Empieza a grabar a .txt solo al abrir la app o esta pestaña")
                    .changed()
                {
                    mon.update_cfg(|c| c.log_auto = auto);
                    if auto
                        && mon.recording().is_none()
                        && let Err(e) = mon.start_recording()
                    {
                        self.status = Some((format!("No se pudo grabar: {e}"), true));
                    }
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

        let mut sa = if wrap {
            egui::ScrollArea::vertical()
        } else {
            egui::ScrollArea::both()
        };
        sa = sa
            .auto_shrink([false, false])
            .stick_to_bottom(self.autoscroll);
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
                let job = line_job(
                    line,
                    self.timestamps,
                    &font,
                    &theme,
                    wrap.then_some(cols as f32 * cw),
                );
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let rect = egui::Rect::from_min_size(
                    origin + vec2(0.0, row as f32 * row_h),
                    vec2(content_w, rows as f32 * row_h),
                );
                ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                    ui.add(
                        egui::Label::new(galley)
                            .selectable(true)
                            .wrap_mode(egui::TextWrapMode::Extend),
                    );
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
                        asc.push(if b.is_ascii_graphic() || b == b' ' {
                            b as char
                        } else {
                            '.'
                        });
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
        theme::card(theme::SURFACE)
            .inner_margin(egui::Margin::symmetric(6, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::icon_toggle(
                        ui,
                        &mut self.input_hex,
                        icon::BINARY,
                        "Enviar como bytes hex (ej: 01 02 ff)",
                    );
                    let w = ui.available_width() - 40.0;
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.input)
                            .font(egui::TextStyle::Monospace)
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::symmetric(4, 6))
                            .align(egui::Align2::LEFT_CENTER)
                            .hint_text(if self.input_hex {
                                "01 02 ff…"
                            } else {
                                "Enviar al dispositivo…"
                            })
                            .desired_width(w),
                    );
                    if r.has_focus() && !self.history.is_empty() {
                        let (up, down) = ui.input(|i| {
                            (
                                i.key_pressed(egui::Key::ArrowUp),
                                i.key_pressed(egui::Key::ArrowDown),
                            )
                        });
                        if up {
                            let p = self
                                .hist_pos
                                .map_or(self.history.len() - 1, |p| p.saturating_sub(1));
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
                    let send = theme::solid_btn(ui, icon::PAPER_PLANE_RIGHT, "", theme::ACCENT)
                        .on_hover_text("Enviar");
                    if (send.clicked() || enter) && !self.input.is_empty() {
                        let le = mon.cfg().line_ending;
                        let res = if self.input_hex {
                            parse_hex(&self.input)
                                .and_then(|b| mon.send(&b, &format!("[hex] {}", self.input)))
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
            });
    }

    fn status_row(&mut self, ui: &mut Ui, mon: &Arc<Monitor>) {
        let cfg = mon.cfg();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (color, txt) = if mon.is_connected() {
                (theme::GREEN, "Conectado")
            } else if mon.is_running() {
                (theme::YELLOW, "Esperando puerto")
            } else {
                (theme::MUTED, "Detenido")
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(theme::dot(color, 9.0));
                ui.label(RichText::new(txt).small().color(color));
            });
            let small = |t: String| RichText::new(t).small().color(theme::MUTED);
            let (lines, first) = {
                let b = mon.buf();
                (b.len(), b.first_no())
            };
            let parity = match cfg.parity {
                Parity::None => 'N',
                Parity::Odd => 'O',
                Parity::Even => 'E',
            };
            ui.label(small(format!(
                "{} {}{}{}",
                cfg.baud, cfg.data_bits, parity, cfg.stop_bits
            )));
            ui.label(small(format!("{}  {lines}", icon::LIST_BULLETS)))
                .on_hover_text(format!("{lines} líneas en memoria (desde la #{first})"));
            ui.label(small(format!(
                "{} {}   {} {}",
                icon::ARROW_DOWN,
                human_bytes(mon.rx_bytes.load(std::sync::atomic::Ordering::Relaxed)),
                icon::ARROW_UP,
                human_bytes(mon.tx_bytes.load(std::sync::atomic::Ordering::Relaxed)),
            )))
            .on_hover_text("Recibido / enviado");
            if let Some((msg, err)) = &self.status {
                let c = if *err { theme::RED } else { theme::MUTED };
                let ic = if *err {
                    icon::WARNING
                } else {
                    icon::CHECK_CIRCLE
                };
                ui.label(RichText::new(format!("{ic} {msg}")).small().color(c));
            }
        });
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
    fn new(_ui: &Ui) -> Self {
        Self {
            text: theme::TEXT,
            dim: Color32::from_rgb(0x5c, 0x64, 0x73),
            tx: theme::CYAN,
            sys: theme::YELLOW,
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
        job.append(
            &format!("{} ", line.fmt_ts()),
            0.0,
            TextFormat::simple(font.clone(), th.dim),
        );
    }
    let plain = TextFormat {
        italics: line.kind == Kind::Sys,
        ..TextFormat::simple(font.clone(), base)
    };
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
            underline: if st.underline {
                Stroke::new(1.0, fg)
            } else {
                Stroke::NONE
            },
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
        if self.filter != filter
            || self.scanned_to < buf.first_no()
            || self.scanned_to > buf.end_no()
        {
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
        if cols != self.cols
            || ts != self.ts
            || buf.layout_epoch != self.epoch
            || buf.first_no() < self.start_no
        {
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
        if i == 0 {
            0
        } else {
            self.cum[i - 1] - self.base
        }
    }

    fn rows_of(&self, i: usize) -> u64 {
        self.cum[i] - self.base - self.row_of(i)
    }

    fn line_at_row(&self, r: u64) -> usize {
        self.cum.partition_point(|&c| c - self.base <= r)
    }
}
