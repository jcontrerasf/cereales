//! Ventana principal: árbol de tiles (pestañas + divisiones arrastrables) con un monitor por pane.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crossbeam_channel::{Receiver, Sender};
use egui::{RichText, Ui};
use egui_tiles::{Container, SimplificationOptions, Tile, TileId, Tiles, Tree, UiResponse};
use serde::{Deserialize, Serialize};

use crate::monitor::{Monitor, SerialConfig};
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
        let m = Monitor::new(id, cfg, self.ctx.clone());
        self.monitors.write().unwrap().push(Arc::clone(&m));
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
                p == key || std::path::Path::new(&p).file_name().is_some_and(|f| f == key)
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
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mcp_port: Option<u16>,
    ) -> Self {
        let (tx, req_rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(Shared {
            monitors: RwLock::new(Vec::new()),
            next_id: AtomicU64::new(1),
            ctx: cc.egui_ctx.clone(),
            requests: tx,
        });
        let saved: Saved = cc.storage.and_then(|s| eframe::get_value(s, STORAGE_KEY)).unwrap_or_default();
        let mut cfgs = saved.monitors;
        if cfgs.is_empty() {
            cfgs.push(SerialConfig::default());
        }
        let panes = cfgs.into_iter().map(|c| Pane::new(shared.new_monitor(c))).collect();
        let tree = build_tree(saved.layout, panes);

        let mcp_url = match mcp_port {
            Some(port) => crate::mcp::serve(Arc::clone(&shared), port),
            None => Err("desactivado".into()),
        };
        let mut ports = PortCache::default();
        ports.refresh();
        Self { tree, shared, req_rx, ports, layout: saved.layout, mcp_url }
    }

    fn panes(&self) -> Vec<&Pane> {
        self.tree.tiles.tiles().filter_map(|t| if let Tile::Pane(p) = t { Some(p) } else { None }).collect()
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
                    self.tree.make_active(|_, t| matches!(t, Tile::Pane(p) if p.mon.id == id));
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
            egui::Color32::from_rgb(0x5c, 0xc8, 0x5c)
        } else if m.is_running() {
            egui::Color32::from_rgb(0xd7, 0xba, 0x48)
        } else {
            egui::Color32::GRAY
        };
        let mut job = egui::text::LayoutJob::default();
        let font = egui::FontId::proportional(13.0);
        job.append("⏺ ", 0.0, egui::TextFormat::simple(font.clone(), color));
        job.append(&m.title(), 0.0, egui::TextFormat::simple(font.clone(), egui::Color32::from_gray(210)));
        if m.buf().sink.is_some() {
            job.append("  ⏺", 0.0, egui::TextFormat::simple(font, egui::Color32::from_rgb(0xe0, 0x40, 0x40)));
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
        SimplificationOptions { all_panes_must_have_tabs: true, ..Default::default() }
    }

    fn tab_bar_height(&self, _style: &egui::Style) -> f32 {
        26.0
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.handle_requests();

        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new("+ Abrir monitor").color(egui::Color32::WHITE))
                        .fill(egui::Color32::from_rgb(0x2b, 0x6c, 0xd8)))
                    .clicked()
                {
                    // Sugiere el primer puerto libre.
                    self.ports.refresh();
                    let used: Vec<String> = self.panes().iter().map(|p| p.mon.cfg().port).collect();
                    let port = self.ports.ports.iter().map(|p| p.0.clone()).find(|p| !used.contains(p));
                    let cfg = SerialConfig { port: port.unwrap_or_default(), ..Default::default() };
                    let m = self.shared.new_monitor(cfg);
                    self.add_pane(Pane::new(m));
                }
                ui.separator();
                ui.label("Distribución:");
                for (l, txt, hover) in [
                    (Layout::Tabs, "Pestañas", "Todos en pestañas"),
                    (Layout::Horizontal, "Lado a lado", "Columnas"),
                    (Layout::Vertical, "Apilados", "Filas"),
                    (Layout::Grid, "Cuadrícula", "Cuadrícula (2×2 con 4)"),
                ] {
                    if ui.selectable_label(self.layout == l, txt).on_hover_text(hover).clicked() {
                        self.set_layout(l);
                    }
                }
                ui.label(RichText::new("(también puedes arrastrar pestañas para dividir)").small().weak());

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match &self.mcp_url {
                        Ok(url) => {
                            let cmd = format!("claude mcp add --transport http cereales {url}");
                            if ui.small_button("📋").on_hover_text(format!("Copiar:\n{cmd}")).clicked() {
                                ui.ctx().copy_text(cmd);
                            }
                            ui.label(RichText::new(format!("MCP {url}")).small().color(egui::Color32::from_rgb(0x5c, 0xc8, 0x5c)));
                        }
                        Err(e) => {
                            ui.label(RichText::new(format!("MCP: {e}")).small().weak());
                        }
                    }
                });
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            if self.tree.root.is_none() || self.panes().is_empty() {
                ui.centered_and_justified(|ui| ui.label("Sin monitores. Usa «＋ Abrir monitor»."));
                return;
            }
            let mut b = Behavior { ports: &mut self.ports, closed: Vec::new() };
            self.tree.ui(&mut b, ui);
            for id in b.closed {
                self.shared.remove(id);
            }
        });
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let mut panes = self.panes();
        panes.sort_by_key(|p| p.mon.id);
        let saved = Saved { monitors: panes.iter().map(|p| p.mon.cfg()).collect(), layout: self.layout };
        eframe::set_value(storage, STORAGE_KEY, &saved);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        for m in self.shared.monitors.read().unwrap().iter() {
            m.stop();
            m.stop_recording();
        }
    }
}
