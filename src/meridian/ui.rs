//! Отличия XML интерфейса М113.
use crate::ui::Ui;

pub(crate) fn video_options(ui: &mut Ui, page: usize) {
    // Общая раскладка и прокрутка ищут строку по именам базовой игры.
    for (src, dst) in [("cbBloom", "cbBlum"), ("emboss_cbBloom", "emboss_cbBlum"), ("lblBloom", "lblBlum")] {
        if let Some(w) = ui.find(page, src).filter(|_| ui.find(page, dst).is_none()) {
            ui.wnds[w].name = dst.into();
        }
    }
}

pub(crate) fn campaign_gauges(ui: &mut Ui, root: usize) {
    // Образцы полосы и цифр — соседи wndFullDurability на месте топлива.
    if ui.find(root, "wndFullDurability").is_some() {
        for id in ui.wnds[root].children.clone() {
            if ui.wnds[id].name.starts_with("wndFullDur") {
                ui.show(id, false);
            }
        }
    }
}
