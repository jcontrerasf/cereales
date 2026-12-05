#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod buffer;
mod mcp;
mod monitor;
mod theme;
mod view;

const DEFAULT_MCP_PORT: u16 = 7878;

fn main() -> eframe::Result {
    let mut mcp_port = std::env::var("CEREALES_MCP_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .or(Some(DEFAULT_MCP_PORT));
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--mcp-port" => mcp_port = args.next().and_then(|p| p.parse().ok()),
            "--no-mcp" => mcp_port = None,
            "-h" | "--help" => {
                println!(
                    "cereal (Cereales): monitor serial con MCP\n\n  --mcp-port N   puerto del servidor MCP (def. {DEFAULT_MCP_PORT}, env CEREALES_MCP_PORT)\n  --no-mcp       sin servidor MCP"
                );
                return Ok(());
            }
            _ => {}
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cereales")
            .with_app_id("cereales")
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([480.0, 300.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/cereales-64.png"))
                    .expect("ícono PNG válido"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "cereales",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, mcp_port)))),
    )
}
