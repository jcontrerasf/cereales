//! Ventana principal: árbol de tiles (pestañas + divisiones arrastrables) con un monitor por pane.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crossbeam_channel::{Receiver, Sender};
use egui::{RichText, Ui};
use egui_tiles::{Container, SimplificationOptions, Tile, TileId, Tiles, Tree, UiResponse};
use serde::{Deserialize, Serialize};

use crate::monitor::{Monitor, SerialConfig};
use crate::theme::{self, icon};
use crate::view::{Pane, PortCache};

/// Estado compartido con el servidor MCP.
pub struct Shared {
    pub monitors: RwLock<Vec<Arc<Monitor>>>,
    next_id: AtomicU64,
    pub ctx: egui::Context,
    pub requests: Sender<AppReq>,
}

pub enum AppReq {
    Add(Arc<Monitor>),
    Close(u64),
    Focus(u64),
}

impl Shared {
    pub fn new_monitor(&self, cfg: SerialConfig) -> Arc<Monitor> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let auto_log = cfg.log_auto;
        let m = Monitor::new(id, cfg, self.ctx.clone());
        self.monitors.write().unwrap().push(Arc::clone(&m));
        if auto_log && let Err(e) = m.start_recording() {
            m.sys(&format!("No se pudo grabar: {e}"));
        }
        m
    }

    pub fn find(&self, key: &str) -> Option<Arc<Monitor>> {
        let mons = self.monitors.read().unwrap();
        let key = key.trim().trim_start_matches('#');
        if let Ok(id) = key.parse::<u64>()
            && let Some(m) = mons.iter().find(|m| m.id == id)
        {
            return Some(Arc::clone(m));
        }
        mons.iter()
            .find(|m| {
                let p = m.cfg().port;
                p == key
                    || std::path::Path::new(&p)
                        .file_name()
                        .is_some_and(|f| f == key)
            })
            .cloned()
    }

    fn remove(&self, id: u64) {
        let m = {
            let mut mons = self.monitors.write().unwrap();
            let i = mons.iter().position(|m| m.id == id);
            i.map(|i| mons.remove(i))
        };
        if let Some(m) = m {
            m.stop();
            m.stop_recording();
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    monitors: Vec<SerialConfig>,
    layout: Layout,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq)]
enum Layout {
    #[default]
    Tabs,
    Horizontal,
    Vertical,
    Grid,
}

pub struct App {
    tree: Tree<Pane>,
    shared: Arc<Shared>,
    req_rx: Receiver<AppReq>,
    ports: PortCache,
    layout: Layout,
    mcp_url: Result<String, String>,
}

const STORAGE_KEY: &str = "cereales";

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, mcp_port: Option<u16>) -> Self {
        theme::apply(&cc.egui_ctx);
        let (tx, req_rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(Shared {
            monitors: RwLock::new(Vec::new()),
            next_id: AtomicU64::new(1),
            ctx: cc.egui_ctx.clone(),
            requests: tx,
        });
        let saved: Saved = cc
            .storage
            .and_then(|s| eframe::get_value(s, STORAGE_KEY))
            .unwrap_or_default();
        let mut cfgs = saved.monitors;
        if cfgs.is_empty() {
            cfgs.push(SerialConfig::default());
        }
        let panes = cfgs
            .into_iter()
            .map(|c| Pane::new(shared.new_monitor(c)))
            .collect();
        let tree = build_tree(saved.layout, panes);

        let mcp_url = match mcp_port {
            Some(port) => crate::mcp::serve(Arc::clone(&shared), port),
            None => Err("desactivado".into()),
        };
        let mut ports = PortCache::default();
        ports.refresh();
        Self {
            tree,
            shared,
            req_rx,
            ports,
            layout: saved.layout,
            mcp_url,
        }
    }

    fn panes(&self) -> Vec<&Pane> {
        self.tree
            .tiles
            .tiles()
            .filter_map(|t| if let Tile::Pane(p) = t { Some(p) } else { None })
            .collect()
    }

    fn add_pane(&mut self, pane: Pane) {
        let id = self.tree.tiles.insert_pane(pane);
        match self.tree.root {
            None => self.tree.root = Some(self.tree.tiles.insert_tab_tile(vec![id])),
            Some(root) => match self.tree.tiles.get_mut(root) {
                Some(Tile::Container(c)) => {
                    c.add_child(id);
                    if let Container::Tabs(t) = c {
                        t.set_active(id);
                    }
                }
                _ => {
                    let tabs = self.tree.tiles.insert_tab_tile(vec![root, id]);
                    self.tree.root = Some(tabs);
                }
            },
        }
    }

    fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
        let ids: Vec<TileId> = self
            .tree
            .tiles
            .iter()
            .filter(|(_, t)| matches!(t, Tile::Pane(_)))
            .map(|(id, _)| *id)
            .collect();
        let mut panes: Vec<Pane> = ids
            .into_iter()
            .filter_map(|id| match self.tree.tiles.remove(id) {
                Some(Tile::Pane(p)) => Some(p),
                _ => None,
            })
            .collect();
        panes.sort_by_key(|p| p.mon.id);
        self.tree = build_tree(layout, panes);
    }

    fn handle_requests(&mut self) {
        while let Ok(req) = self.req_rx.try_recv() {
            match req {
                AppReq::Add(m) => self.add_pane(Pane::new(m)),
                AppReq::Close(id) => {
                    let tile = self.tree.tiles.iter().find_map(|(tid, t)| match t {
                        Tile::Pane(p) if p.mon.id == id => Some(*tid),
                        _ => None,
                    });
                    if let Some(t) = tile {
                        self.tree.remove_recursively(t);
                    }
                    self.shared.remove(id);
                }
                AppReq::Focus(id) => {
                    self.tree
                        .make_active(|_, t| matches!(t, Tile::Pane(p) if p.mon.id == id));
                }
            }
        }
    }
}

fn build_tree(layout: Layout, panes: Vec<Pane>) -> Tree<Pane> {
    let mut tiles = Tiles::default();
    let ids: Vec<TileId> = panes.into_iter().map(|p| tiles.insert_pane(p)).collect();
    let root = match layout {
        Layout::Tabs => tiles.insert_tab_tile(ids),
        Layout::Horizontal => tiles.insert_horizontal_tile(ids),
        Layout::Vertical => tiles.insert_vertical_tile(ids),
        Layout::Grid => tiles.insert_grid_tile(ids),
    };
    Tree::new(egui::Id::unique("cereales_tree"), root, tiles)
}

struct Behavior<'a> {
    ports: &'a mut PortCache,
    closed: Vec<u64>,
}

impl egui_tiles::Behavior<Pane> for Behavior<'_> {
    fn pane_ui(&mut self, ui: &mut Ui, _tile_id: TileId, pane: &mut Pane) -> UiResponse {
        pane.ui(ui, self.ports);
        UiResponse::None
    }

    fn tab_title_for_pane(&mut self, pane: &Pane) -> egui::WidgetText {
        let m = &pane.mon;
        let color = if m.is_connected() {
            theme::GREEN
        } else if m.is_running() {
            theme::YELLOW
        } else {
            theme::MUTED.gamma_multiply(0.7)
        };
        let mut job = egui::text::LayoutJob::default();
        let font = egui::FontId::proportional(13.0);
        job.append(
            egui_phosphor::fill::CIRCLE,
            0.0,
            egui::TextFormat::simple(theme::fill_font(9.0), color),
        );
        // PLACEHOLDER: toma el color activo/inactivo de la pestaña.
        job.append(
            &format!("  {}", m.title()),
            0.0,
            egui::TextFormat::simple(font, egui::Color32::PLACEHOLDER),
        );
        if m.buf().sink.is_some() {
            job.append(
                &format!("  {}", icon::RECORD),
                0.0,
                egui::TextFormat::simple(egui::FontId::proportional(13.0), theme::RED),
            );
        }
        job.into()
    }

    fn is_tab_closable(&self, _tiles: &Tiles<Pane>, _tile_id: TileId) -> bool {
        true
    }

    fn on_tab_close(&mut self, tiles: &mut Tiles<Pane>, tile_id: TileId) -> bool {
        if let Some(Tile::Pane(p)) = tiles.get(tile_id) {
            self.closed.push(p.mon.id);
        }
        true
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions {
            all_panes_must_have_tabs: true,
            ..Default::default()
        }
    }

    fn tab_bar_height(&self, _style: &egui::Style) -> f32 {
        32.0
    }

    fn gap_width(&self, _style: &egui::Style) -> f32 {
        4.0
    }

    fn tab_bar_color(&self, _visuals: &egui::Visuals) -> egui::Color32 {
        theme::BG
    }

    fn tab_bg_color(
        &self,
        _v: &egui::Visuals,
        _t: &Tiles<Pane>,
        _id: TileId,
        state: &egui_tiles::TabState,
    ) -> egui::Color32 {
        if state.active {
            theme::SURFACE
        } else {
            egui::Color32::TRANSPARENT
        }
    }

    fn tab_outline_stroke(
        &self,
        _v: &egui::Visuals,
        _t: &Tiles<Pane>,
        _id: TileId,
        _s: &egui_tiles::TabState,
    ) -> egui::Stroke {
        egui::Stroke::NONE
    }

    fn tab_bar_hline_stroke(&self, _visuals: &egui::Visuals) -> egui::Stroke {
        egui::Stroke::new(1.0, theme::BORDER)
    }

    fn tab_text_color(
        &self,
        _v: &egui::Visuals,
        _t: &Tiles<Pane>,
        _id: TileId,
        state: &egui_tiles::TabState,
    ) -> egui::Color32 {
        if state.active {
            theme::TEXT
        } else {
            theme::MUTED
        }
    }

    fn resize_stroke(&self, _ui: &Ui, _id: egui::Id, state: egui::HighlightState) -> egui::Stroke {
        match state {
            egui::HighlightState::Idle => egui::Stroke::new(1.0, theme::BORDER),
            _ => egui::Stroke::new(2.0, theme::ACCENT),
        }
    }
}

impl App {
    fn new_suggested_monitor(&mut self) {
        // Sugiere el primer puerto libre.
        self.ports.refresh();
        let used: Vec<String> = self.panes().iter().map(|p| p.mon.cfg().port).collect();
        let port = self
            .ports
            .ports
            .iter()
            .map(|p| p.0.clone())
            .find(|p| !used.contains(p));
        let cfg = SerialConfig {
            port: port.unwrap_or_default(),
            ..Default::default()
        };
        let m = self.shared.new_monitor(cfg);
        self.add_pane(Pane::new(m));
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(
                RichText::new(icon::WAVE_SQUARE)
                    .size(20.0)
                    .color(theme::ACCENT),
            );
            ui.label(
                RichText::new("Cereales")
                    .size(16.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(6.0);
            if theme::solid_btn(ui, icon::PLUS, "Monitor", theme::ACCENT)
                .on_hover_text("Abrir otro monitor")
                .clicked()
            {
                self.new_suggested_monitor();
            }
            theme::vsep(ui);
            let mut layout = self.layout;
            if theme::segmented(
                ui,
                &mut layout,
                &[
                    (Layout::Tabs, icon::BROWSERS, "Pestañas"),
                    (Layout::Horizontal, icon::COLUMNS, "Lado a lado"),
                    (Layout::Vertical, icon::ROWS, "Apilados"),
                    (Layout::Grid, icon::SQUARES_FOUR, "Cuadrícula"),
                ],
            ) {
                self.set_layout(layout);
            }
            ui.label(
                RichText::new("arrastra una pestaña para dividir")
                    .small()
                    .color(theme::MUTED.gamma_multiply(0.8)),
            );

            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match &self.mcp_url {
                    Ok(url) => {
                        let cmd = format!("claude mcp add --transport http cereales {url}");
                        if theme::icon_btn(
                            ui,
                            icon::COPY,
                            &format!("Copiar comando para Claude Code:\n{cmd}"),
                        )
                        .clicked()
                        {
                            ui.ctx().copy_text(cmd);
                        }
                        let port = url
                            .rsplit(':')
                            .next()
                            .unwrap_or("")
                            .trim_end_matches("/mcp");
                        theme::chip(
                            ui,
                            RichText::new(format!("{}  MCP :{port}", icon::ROBOT))
                                .small()
                                .color(theme::GREEN),
                            theme::GREEN.gamma_multiply(0.12),
                        )
                        .on_hover_text(format!("Servidor MCP activo en {url}"));
                    }
                    Err(e) => {
                        theme::chip(
                            ui,
                            RichText::new(format!("{}  MCP off", icon::ROBOT))
                                .small()
                                .color(theme::MUTED),
                            theme::SURFACE2,
                        )
                        .on_hover_text(e.as_str());
                    }
                },
            );
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.handle_requests();

        egui::Panel::top("top")
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 10,
                        top: 8,
                        bottom: 6,
                    }),
            )
            .show(ui, |ui| self.top_bar(ui));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin {
                        left: 6,
                        right: 6,
                        top: 0,
                        bottom: 6,
                    }),
            )
            .show(ui, |ui| {
                if self.tree.root.is_none() || self.panes().is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        ui.label(RichText::new(icon::PLUGS).size(42.0).color(theme::MUTED));
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Sin monitores abiertos")
                                .size(15.0)
                                .color(theme::TEXT),
                        );
                        ui.add_space(8.0);
                        if theme::solid_btn(ui, icon::PLUS, "Abrir monitor", theme::ACCENT)
                            .clicked()
                        {
                            self.new_suggested_monitor();
                        }
                    });
                    return;
                }
                let mut b = Behavior {
                    ports: &mut self.ports,
                    closed: Vec::new(),
                };
                self.tree.ui(&mut b, ui);
                for id in b.closed {
                    self.shared.remove(id);
                }
            });
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let mut panes = self.panes();
        panes.sort_by_key(|p| p.mon.id);
        let saved = Saved {
            monitors: panes.iter().map(|p| p.mon.cfg()).collect(),
            layout: self.layout,
        };
        eframe::set_value(storage, STORAGE_KEY, &saved);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for m in self.shared.monitors.read().unwrap().iter() {
            m.stop();
            m.stop_recording();
        }
    }
}
