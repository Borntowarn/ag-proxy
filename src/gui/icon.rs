//! Baked 64x64 RGBA window icons.

use eframe::egui;

const ICON_W: u32 = 64;
const ICON_H: u32 = 64;
const ICON_RGBA: &[u8] = include_bytes!("../../assets/icon_64.rgba");
const ICON_DARK_RGBA: &[u8] = include_bytes!("../../assets/icon_64_dark.rgba");

pub fn window_icon_for_theme(dark: bool) -> Option<egui::IconData> {
    let bytes = if dark { ICON_DARK_RGBA } else { ICON_RGBA };
    if bytes.len() != (ICON_W * ICON_H * 4) as usize {
        return None;
    }
    Some(egui::IconData {
        rgba: bytes.to_vec(),
        width: ICON_W,
        height: ICON_H,
    })
}

pub fn window_icon() -> Option<egui::IconData> {
    window_icon_for_theme(false)
}
