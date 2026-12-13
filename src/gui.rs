//! Giao diện tiếng Việt (egui).

use std::time::Duration;

use eframe::egui;

use crate::engine::{Command, ConnState, ControlState, EngineHandle, Status};
use crate::i18n;
use crate::protocol::{Os, Side};

pub struct App {
    engine: EngineHandle,
    pair_addr: String,
    pair_code: String,
    name_edit: Option<String>,
}

impl App {
    pub fn new(engine: EngineHandle) -> Self {
        App { engine, pair_addr: String::new(), pair_code: String::new(), name_edit: None }
    }

    fn header(&mut self, ui: &mut egui::Ui, st: &Status) {
        ui.heading(crate::APP_NAME);
        ui.label(i18n::TAGLINE);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Tên máy này:");
            match &mut self.name_edit {
                Some(name) => {
                    ui.text_edit_singleline(name);
                    if ui.button("Lưu").clicked() {
                        let name = name.trim().to_string();
                        if !name.is_empty() {
                            self.engine.send(Command::SetDeviceName(name));
                        }
                        self.name_edit = None;
                    }
                }
                None => {
                    ui.strong(&st.device_name);
                    if ui.small_button("Đổi tên").clicked() {
                        self.name_edit = Some(st.device_name.clone());
                    }
                }
            }
        });
        ui.label(format!("Hệ điều hành: {} · Cổng: {}", st.os.label(), st.listen_port));
    }

    fn status(&mut self, ui: &mut egui::Ui, st: &Status) {
        let color = match st.connection {
            ConnState::Connected => egui::Color32::from_rgb(40, 160, 70),
            ConnState::Offline => egui::Color32::from_rgb(200, 140, 30),
            ConnState::NotPaired => egui::Color32::GRAY,
        };
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 5.0, color);
            ui.strong(st.connection.label());
            if st.connection == ConnState::Connected {
                ui.label("·");
                ui.label(st.control.label());
            }
        });
        if st.control == ControlState::Controlling {
            ui.label(i18n::RETURN_HOTKEY);
        }
    }

    fn peer(&mut self, ui: &mut egui::Ui, st: &Status) {
        let Some(peer) = &st.peer else { return };
        ui.group(|ui| {
            ui.strong(format!("Máy đã ghép nối: {} ({})", peer.name, peer.os.label()));
            if let Some(addr) = &peer.addr {
                ui.label(format!("Địa chỉ: {addr}"));
            }
            ui.horizontal(|ui| {
                ui.label("Máy kia nằm ở:");
                let mut side = peer.side;
                ui.radio_value(&mut side, Side::Left, "Bên trái");
                ui.radio_value(&mut side, Side::Right, "Bên phải");
                if side != peer.side {
                    self.engine.send(Command::SetSide(side));
                }
            });
            if ui.button("Huỷ ghép nối").clicked() {
                self.engine.send(Command::Forget);
            }
        });
    }

    fn pairing(&mut self, ui: &mut egui::Ui, st: &Status) {
        ui.group(|ui| {
            ui.strong(if st.peer.is_some() { "Ghép nối lại / máy khác" } else { "Ghép nối" });
            match &st.pairing_code {
                Some(code) => {
                    ui.label("Nhập mã này trên máy kia:");
                    ui.label(egui::RichText::new(spaced(code)).size(32.0).monospace().strong());
                    if ui.button("Huỷ mã").clicked() {
                        self.engine.send(Command::CancelPairing);
                    }
                }
                None => {
                    if ui.button("Hiện mã ghép nối trên máy này").clicked() {
                        self.engine.send(Command::StartPairing);
                    }
                }
            }
            ui.separator();
            ui.label("Hoặc nhập mã đang hiện trên máy kia:");
            if !st.discovered.is_empty() {
                ui.label("Máy tìm thấy trong mạng LAN:");
                for d in &st.discovered {
                    let text = format!("{} ({}) — {}", d.name, d.os.label(), d.addr);
                    if ui.selectable_label(self.pair_addr == d.addr, text).clicked() {
                        self.pair_addr = d.addr.clone();
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.label("Địa chỉ IP:");
                ui.add(egui::TextEdit::singleline(&mut self.pair_addr).hint_text("192.168.1.20").desired_width(160.0));
            });
            ui.horizontal(|ui| {
                ui.label("Mã 6 số:");
                ui.add(egui::TextEdit::singleline(&mut self.pair_code).hint_text("123 456").desired_width(100.0));
                let ready = !self.pair_addr.trim().is_empty() && !self.pair_code.trim().is_empty() && !st.pairing_busy;
                if ui.add_enabled(ready, egui::Button::new("Ghép nối")).clicked() {
                    self.engine.send(Command::PairWith {
                        addr: self.pair_addr.trim().to_string(),
                        code: self.pair_code.trim().to_string(),
                    });
                    self.pair_code.clear();
                }
                if st.pairing_busy {
                    ui.spinner();
                }
            });
        });
    }

    fn options(&mut self, ui: &mut egui::Ui, st: &Status) {
        ui.collapsing("Tuỳ chọn", |ui| {
            let mut cmd = st.cmd_as_ctrl;
            if ui.checkbox(&mut cmd, "Đổi phím Command (Mac) với Ctrl (Windows/Linux)").changed() {
                self.engine.send(Command::SetCmdAsCtrl(cmd));
            }
            let mut clip = st.sync_clipboard;
            if ui.checkbox(&mut clip, "Đồng bộ clipboard (văn bản)").changed() {
                self.engine.send(Command::SetClipboardSync(clip));
            }
            let mut res = st.edge_resistance;
            if ui.add(egui::Slider::new(&mut res, 1..=10).text("Độ \"cứng\" của mép màn hình")).changed() {
                self.engine.send(Command::SetEdgeResistance(res));
            }
        });
    }
}

fn spaced(code: &str) -> String {
    if code.len() == 6 { format!("{} {}", &code[..3], &code[3..]) } else { code.to_string() }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let st = self.engine.snapshot();
        egui::Frame::central_panel(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                self.header(ui, &st);
                ui.separator();
                self.status(ui, &st);
                if !st.can_control {
                    ui.label(i18n::LINUX_RECEIVE_ONLY);
                }
                if st.os == Os::MacOs {
                    ui.small(i18n::MAC_PERMISSIONS);
                }
                ui.add_space(6.0);
                self.peer(ui, &st);
                self.pairing(ui, &st);
                self.options(ui, &st);
                ui.collapsing("Nhật ký", |ui| {
                    for line in st.log.iter().rev() {
                        ui.small(line);
                    }
                });
                ui.add_space(8.0);
                ui.small(format!("{} · v{}", i18n::AUTHOR_LINE, crate::VERSION));
            });
        });
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

/// Phông mặc định của egui thiếu dấu tiếng Việt (ộ, ữ…), nên nhúng Be Vietnam Pro (OFL).
fn install_fonts(ctx: &egui::Context) {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    ctx.add_font(FontInsert::new(
        "BeVietnamPro",
        egui::FontData::from_static(include_bytes!("../assets/fonts/BeVietnamPro-Regular.ttf")),
        vec![
            InsertFontFamily { family: egui::FontFamily::Proportional, priority: FontPriority::Highest },
            InsertFontFamily { family: egui::FontFamily::Monospace, priority: FontPriority::Lowest },
        ],
    ));
}

pub fn run(engine: EngineHandle) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("{} — Hiệp Phạm", crate::APP_NAME))
            .with_inner_size([440.0, 640.0])
            .with_min_inner_size([360.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        crate::APP_NAME,
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            Ok(Box::new(App::new(engine)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("không mở được cửa sổ: {e}"))
}
