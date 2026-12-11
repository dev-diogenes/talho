#![windows_subsystem = "windows"]

mod gpu;
mod janela;

use eframe::egui;

fn main() -> eframe::Result {
    let op = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Talho")
            .with_inner_size([1280.0, 800.0])
            // Nos testes a janela fica no tamanho fixo, para as fotos saírem iguais.
            .with_maximized(std::env::var_os("TALHO_ROTEIRO").is_none())
            .with_min_inner_size([860.0, 560.0])
            .with_drag_and_drop(true),
        depth_buffer: 24,
        multisampling: 4,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("Talho", op, Box::new(|cc| Ok(Box::new(janela::Talho::novo(cc)?))))
}
