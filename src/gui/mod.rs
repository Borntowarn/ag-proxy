//! Minimal native GUI using eframe 0.36.

mod icon;
mod theme;
mod widgets;

use eframe::egui::{self, CornerRadius, Stroke};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use crate::config::ThemeMode;
use crate::launcher::LaunchTarget;
use crate::ops::{self, StatusSnapshot};
use crate::patch::FlagState;
use crate::upstream::ProbeResult;

const WIN_W: f32 = 700.0;
const WIN_H: f32 = 660.0;

enum WorkerCmd {
    Refresh,
    SaveUpstream(String),
    ClearUpstream,
    TestUpstream(String),
    Enable,
    Disable,
    SetAutoPatch(bool),
    SetIneligible(bool),
    SetTheme(ThemeMode),
    Launch(LaunchTarget),
    InstallLauncher,
    AddPath(PathBuf),
}

enum WorkerEvent {
    Status(Box<StatusSnapshot>),
    Busy(Option<String>),
    Message { ok: bool, text: String },
    Probe(Result<(String, ProbeResult), String>),
}

pub struct App {
    cmd_tx: Sender<WorkerCmd>,
    ev_rx: Receiver<WorkerEvent>,
    status: Option<StatusSnapshot>,
    busy: Option<String>,
    banner: Option<(bool, String)>,
    probe: Option<Result<(String, ProbeResult), String>>,
    proxy_input: String,
    proxy_dirty: bool,
    show_secret: bool,
    manual_path_input: String,
    last_icon_dark: Option<bool>,
    theme: ThemeMode,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (ev_tx, ev_rx) = mpsc::channel::<WorkerEvent>();
        let repaint_ctx = cc.egui_ctx.clone();

        thread::spawn(move || worker_loop(cmd_rx, ev_tx, repaint_ctx));
        let _ = cmd_tx.send(WorkerCmd::Refresh);

        let cfg = crate::config::Config::load();
        theme::set_preference(&cc.egui_ctx, cfg.theme);
        Self {
            cmd_tx,
            ev_rx,
            status: None,
            busy: Some("Загрузка состояния…".to_string()),
            banner: None,
            probe: None,
            proxy_input: cfg.upstream.unwrap_or_default(),
            proxy_dirty: false,
            show_secret: false,
            manual_path_input: String::new(),
            last_icon_dark: None,
            theme: cfg.theme,
        }
    }

    fn send(&self, cmd: WorkerCmd) {
        let _ = self.cmd_tx.send(cmd);
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.ev_rx.try_recv() {
            match ev {
                WorkerEvent::Status(snap) => {
                    if !self.proxy_dirty {
                        self.proxy_input = snap.config.upstream.clone().unwrap_or_default();
                    }
                    self.theme = snap.config.theme;
                    self.status = Some(*snap);
                }
                WorkerEvent::Busy(b) => self.busy = b,
                WorkerEvent::Message { ok, text } => self.banner = Some((ok, text)),
                WorkerEvent::Probe(res) => self.probe = Some(res),
            }
        }
    }
}

fn worker_loop(cmd_rx: Receiver<WorkerCmd>, ev_tx: Sender<WorkerEvent>, ctx: egui::Context) {
    let send_ev = |ev: WorkerEvent| {
        let _ = ev_tx.send(ev);
        ctx.request_repaint();
    };
    while let Ok(cmd) = cmd_rx.recv() {
        let label = match &cmd {
            WorkerCmd::Refresh => None,
            WorkerCmd::SaveUpstream(_) => Some("Сохраняю прокси…"),
            WorkerCmd::ClearUpstream => Some("Очищаю прокси…"),
            WorkerCmd::TestUpstream(_) => Some("Проверяю прокси и DNS…"),
            WorkerCmd::Enable => Some("Включаю службу и патчу Antigravity…"),
            WorkerCmd::Disable => Some("Отключаю службу и откатываю патчи…"),
            WorkerCmd::SetAutoPatch(_) => Some("Сохраняю настройку автопатча…"),
            WorkerCmd::SetIneligible(_) => Some("Применяю опцию ineligible…"),
            WorkerCmd::SetTheme(_) => None,
            WorkerCmd::Launch(t) => Some(match t {
                LaunchTarget::Desktop => "Запускаю Antigravity 2.0…",
                LaunchTarget::Ide => "Запускаю Antigravity IDE…",
            }),
            WorkerCmd::InstallLauncher => Some("Создаю ярлык Antigravity (Proxied).app…"),
            WorkerCmd::AddPath(_) => Some("Добавляю путь и сканирую…"),
        };
        if let Some(msg) = label {
            send_ev(WorkerEvent::Busy(Some(msg.to_string())));
        }

        match cmd {
            WorkerCmd::Refresh => {}
            WorkerCmd::SaveUpstream(raw) => match ops::save_upstream(&raw) {
                Ok(masked) => send_ev(WorkerEvent::Message {
                    ok: true,
                    text: format!("Прокси сохранён: {masked}"),
                }),
                Err(err) => send_ev(WorkerEvent::Message { ok: false, text: err }),
            },
            WorkerCmd::ClearUpstream => match ops::clear_upstream() {
                Ok(()) => send_ev(WorkerEvent::Message {
                    ok: true,
                    text: "Прокси очищен (fail-closed: внешний трафик заблокирован)".to_string(),
                }),
                Err(err) => send_ev(WorkerEvent::Message { ok: false, text: err }),
            },
            WorkerCmd::TestUpstream(raw) => {
                let res = ops::test_upstream(Some(&raw));
                send_ev(WorkerEvent::Probe(res));
            }
            WorkerCmd::Enable => match ops::enable() {
                Ok(msg) => send_ev(WorkerEvent::Message { ok: true, text: msg }),
                Err(err) => send_ev(WorkerEvent::Message { ok: false, text: err }),
            },
            WorkerCmd::Disable => match ops::disable() {
                Ok(msg) => send_ev(WorkerEvent::Message { ok: true, text: msg }),
                Err(err) => send_ev(WorkerEvent::Message { ok: false, text: err }),
            },
            WorkerCmd::SetAutoPatch(v) => {
                if let Err(err) = ops::set_auto_patch(v) {
                    send_ev(WorkerEvent::Message { ok: false, text: err });
                }
            }
            WorkerCmd::SetIneligible(v) => match ops::set_ineligible_patch(v) {
                Ok(()) => send_ev(WorkerEvent::Message {
                    ok: true,
                    text: if v {
                        "Опция ineligible → inexigible включена".to_string()
                    } else {
                        "Опция ineligible → inexigible выключена".to_string()
                    },
                }),
                Err(err) => send_ev(WorkerEvent::Message { ok: false, text: err }),
            },
            WorkerCmd::SetTheme(t) => {
                let _ = ops::set_theme(t);
            }
            WorkerCmd::Launch(target) => match ops::launch(target) {
                Ok(()) => send_ev(WorkerEvent::Message {
                    ok: true,
                    text: format!("{} запущен через локальный прокси", target.label()),
                }),
                Err(err) => send_ev(WorkerEvent::Message { ok: false, text: err }),
            },
            WorkerCmd::InstallLauncher => match ops::install_launcher_app() {
                Ok(path) => send_ev(WorkerEvent::Message {
                    ok: true,
                    text: format!("Ярлык создан: {}", path.display()),
                }),
                Err(err) => send_ev(WorkerEvent::Message { ok: false, text: err }),
            },
            WorkerCmd::AddPath(path) => {
                if let Err(err) = ops::add_manual_path(path) {
                    send_ev(WorkerEvent::Message { ok: false, text: err });
                }
            }
        }

        let snap = ops::collect_status();
        send_ev(WorkerEvent::Status(Box::new(snap)));
        send_ev(WorkerEvent::Busy(None));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_events();

        let dark = ui.visuals().dark_mode;
        if self.last_icon_dark != Some(dark) {
            self.last_icon_dark = Some(dark);
            if let Some(ico) = icon::window_icon_for_theme(dark) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Icon(Some(std::sync::Arc::new(ico))));
            }
        }

        let colors = theme::palette(ui);
        let idle = self.busy.is_none();

        egui::Panel::top("top-bar")
            .frame(
                egui::Frame::new()
                    .fill(colors.chrome)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Antigravity Proxy (macOS)");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let next_theme = match self.theme {
                            ThemeMode::System => ThemeMode::Dark,
                            ThemeMode::Dark => ThemeMode::Light,
                            ThemeMode::Light => ThemeMode::System,
                        };
                        let theme_icon = if dark { widgets::SUN } else { widgets::MOON };
                        if ui
                            .button(widgets::icon_text(theme_icon, "", colors.text))
                            .on_hover_text("Переключить тему")
                            .clicked()
                        {
                            self.theme = next_theme;
                            theme::set_preference(ui.ctx(), next_theme);
                            self.send(WorkerCmd::SetTheme(next_theme));
                        }
                        if ui
                            .add_enabled(
                                idle,
                                egui::Button::new(widgets::icon_text(
                                    widgets::REFRESH,
                                    "Обновить",
                                    colors.text,
                                )),
                            )
                            .clicked()
                        {
                            self.send(WorkerCmd::Refresh);
                        }
                    });
                });
            });

        if let Some(busy_text) = &self.busy {
            egui::Panel::bottom("busy-bar")
                .exact_size(32.0)
                .frame(
                    egui::Frame::new()
                        .fill(colors.accent)
                        .inner_margin(egui::Margin::symmetric(16, 4)),
                )
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.add(egui::Spinner::new().size(18.0).color(colors.on_accent));
                        ui.label(
                            egui::RichText::new(busy_text)
                                .strong()
                                .color(colors.on_accent),
                        );
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(colors.bg)
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_body(self, ui, idle);
                    });
            });
    }
}

fn render_body(app: &mut App, ui: &mut egui::Ui, idle: bool) {
    let colors = theme::palette(ui);

    // Status card
    let mut toggle_action: Option<WorkerCmd> = None;
    let mut save_before_enable = false;
    widgets::card_frame(colors).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if let Some(snap) = &app.status {
            let active = snap.config.enabled && snap.proxy_listening && snap.upstream_masked.is_some();
            let (badge_color, title) = if active {
                (colors.ok, "Проксирование активно (fail-closed)")
            } else if snap.config.enabled {
                (colors.warn, "Включено, но служба или апстрим не готовы")
            } else {
                (colors.muted, "Проксирование выключено")
            };
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(title).size(15.5).strong().color(badge_color));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if snap.config.enabled {
                        if widgets::command(ui, widgets::POWER, "Выключить", false, idle).clicked() {
                            toggle_action = Some(WorkerCmd::Disable);
                        }
                    } else if widgets::command(ui, widgets::POWER, "Включить всё", true, idle)
                        .clicked()
                    {
                        save_before_enable = true;
                        toggle_action = Some(WorkerCmd::Enable);
                    }
                });
            });
            ui.add_space(4.0);
            let svc_txt = if snap.service_running {
                "работает"
            } else if snap.service_enabled {
                "установлена, не запущена"
            } else {
                "остановлена"
            };
            ui.label(
                egui::RichText::new(format!(
                    "Локальный шлюз: {} ({})  |  launchd: {}",
                    snap.proxy_url,
                    if snap.proxy_listening { "слушает" } else { "не слушает" },
                    svc_txt
                ))
                .small()
                .color(colors.muted),
            );
            ui.label(
                egui::RichText::new(format!(
                    "Апстрим: {}  |  AG_LS_PROXY: {}",
                    snap.upstream_masked.as_deref().unwrap_or("не задан"),
                    snap.launchctl_env.as_deref().unwrap_or("не задана"),
                ))
                .small()
                .color(colors.muted),
            );
        } else {
            ui.label("Считываю состояние системы…");
        }
    });
    if save_before_enable && app.proxy_dirty {
        app.proxy_dirty = false;
        app.send(WorkerCmd::SaveUpstream(app.proxy_input.clone()));
    }
    if let Some(cmd) = toggle_action {
        app.send(cmd);
    }

    if let Some((ok, text)) = &app.banner {
        ui.add_space(8.0);
        let accent = if *ok { colors.ok } else { colors.bad };
        egui::Frame::new()
            .fill(colors.card)
            .stroke(Stroke::new(1.0, accent))
            .corner_radius(CornerRadius::same(theme::RADIUS_SMALL))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(text).color(accent));
            });
    }

    ui.add_space(10.0);

    // Upstream proxy card
    widgets::card_frame(colors).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new("Ваш прокси (HTTP CONNECT или SOCKS5 / socks5h)").strong());
        ui.label(
            egui::RichText::new("Примеры: http://user:pass@1.2.3.4:8080  или  socks5h://user:pass@1.2.3.4:1080")
                .small()
                .color(colors.muted),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let edit = egui::TextEdit::singleline(&mut app.proxy_input)
                .password(!app.show_secret)
                .desired_width(ui.available_width() - 250.0)
                .hint_text("socks5h://login:pass@host:port");
            if ui.add_enabled(idle, edit).changed() {
                app.proxy_dirty = true;
            }
            if ui
                .button(if app.show_secret { "Скрыть" } else { "Показать" })
                .clicked()
            {
                app.show_secret = !app.show_secret;
            }
            if widgets::command(ui, widgets::CHECK, "Сохранить", false, idle).clicked() {
                app.proxy_dirty = false;
                app.send(WorkerCmd::SaveUpstream(app.proxy_input.clone()));
            }
            if widgets::command(ui, widgets::PROXY, "Проверить", false, idle).clicked() {
                app.send(WorkerCmd::TestUpstream(app.proxy_input.clone()));
            }
        });
        if app.status.as_ref().is_some_and(|s| s.config.upstream.is_some()) {
            ui.add_space(2.0);
            if ui.add_enabled(idle, egui::Button::new("Очистить прокси")).clicked() {
                app.proxy_input.clear();
                app.proxy_dirty = false;
                app.send(WorkerCmd::ClearUpstream);
            }
        }
        if let Some(res) = &app.probe {
            ui.add_space(6.0);
            match res {
                Ok((masked, p)) => {
                    let loc_txt = if p.exit_loc.is_empty() {
                        "—".to_string()
                    } else {
                        p.exit_loc.clone()
                    };
                    let color = if p.cloudcode_region_blocked {
                        colors.warn
                    } else {
                        colors.ok
                    };
                    ui.label(
                        egui::RichText::new(format!(
                            "OK ({masked}): IP={}, регион={loc_txt} ({} мс) | CloudCode: {} ({} мс){}",
                            p.exit_ip,
                            p.trace_ms,
                            p.cloudcode_status,
                            p.cloudcode_ms,
                            if p.cloudcode_region_blocked {
                                " [РЕГИОН ОТКЛОНЁН]"
                            } else {
                                ""
                            }
                        ))
                        .small()
                        .color(color),
                    );
                }
                Err(err) => {
                    ui.label(
                        egui::RichText::new(format!("Ошибка проверки: {err}"))
                            .small()
                            .color(colors.bad),
                    );
                }
            }
        }
    });

    ui.add_space(10.0);

    // Launchers & options
    widgets::card_frame(colors).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new("Запуск Antigravity с изоляцией DNS и QUIC").strong());
        ui.label(
            egui::RichText::new(
                "Antigravity IDE.app патчится через out/main.js. Antigravity.app (2.0) имеет проверку app.asar — запускайте его кнопкой ниже или через ярлык.",
            )
            .small()
            .color(colors.muted),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if widgets::command(ui, widgets::SEND, "Запустить Antigravity 2.0", true, idle).clicked()
            {
                app.send(WorkerCmd::Launch(LaunchTarget::Desktop));
            }
            if widgets::command(ui, widgets::SEND, "Запустить Antigravity IDE", false, idle)
                .clicked()
            {
                app.send(WorkerCmd::Launch(LaunchTarget::Ide));
            }
            let launcher_label = if app
                .status
                .as_ref()
                .is_some_and(|s| s.launcher_app_exists)
            {
                "Обновить ярлык Antigravity (Proxied).app"
            } else {
                "Создать ярлык Antigravity (Proxied).app"
            };
            if widgets::command(ui, widgets::FOLDER, launcher_label, false, idle).clicked() {
                app.send(WorkerCmd::InstallLauncher);
            }
        });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);

        if let Some((mut auto_patch, mut inelig)) =
            app.status.as_ref().map(|s| (s.config.auto_patch, s.config.patch_ineligible))
        {
            ui.horizontal(|ui| {
                if widgets::switch(ui, &mut auto_patch, idle, "Автопатч после обновлений").changed() {
                    app.send(WorkerCmd::SetAutoPatch(auto_patch));
                }
                ui.vertical(|ui| {
                    ui.label("Автопатч после обновлений Antigravity");
                    ui.label(
                        egui::RichText::new("Фоновая служба автоматически переподпишет обновлённые бинарники.")
                            .small()
                            .color(colors.muted),
                    );
                });
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if widgets::switch(ui, &mut inelig, idle, "Опциональный патч ineligible").changed() {
                    app.send(WorkerCmd::SetIneligible(inelig));
                }
                ui.vertical(|ui| {
                    ui.label("Опционально: обход клиентской проверки ineligible (по умолчанию выкл.)");
                    ui.label(
                        egui::RichText::new(
                            "Меняет литерал ineligible → inexigible в language_server/agy, если аккаунт всё равно блокируется.",
                        )
                        .small()
                        .color(colors.muted),
                    );
                });
            });
        }
    });

    ui.add_space(10.0);

    // Discovered installs
    widgets::card_frame(colors).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new("Найденные установки Antigravity").strong());
        if let Some(snap) = &app.status {
            if snap.installs.is_empty() {
                ui.label(egui::RichText::new("Установки не найдены.").color(colors.muted));
            } else {
                for inst in &snap.installs {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!("{} — {}", inst.label, inst.root.display()))
                            .small()
                            .strong(),
                    );
                    if inst.has_ide_main_js {
                        let st = if inst.ide_bootstrap_installed {
                            "bootstrap установлен"
                        } else {
                            "сток"
                        };
                        ui.label(
                            egui::RichText::new(format!("  • out/main.js: {st}"))
                                .small()
                                .color(colors.muted),
                        );
                    }
                    for bin in &inst.binaries {
                        let p_txt = match bin.proxy_var {
                            FlagState::Patched => "AG_LS_PROXY",
                            FlagState::Original => "сток (https_proxy)",
                            FlagState::Missing => "нет литерала",
                        };
                        let i_txt = match bin.ineligible {
                            FlagState::Patched => ", inexigible",
                            FlagState::Original => "",
                            FlagState::Missing => "",
                        };
                        let name = bin
                            .path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("binary");
                        ui.label(
                            egui::RichText::new(format!("  • {name}: {p_txt}{i_txt}"))
                                .small()
                                .color(colors.muted),
                        );
                    }
                }
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_enabled(
                idle,
                egui::TextEdit::singleline(&mut app.manual_path_input)
                    .desired_width(ui.available_width() - 150.0)
                    .hint_text("/путь/к/Antigravity.app или папке с agy"),
            );
            if widgets::command(ui, widgets::FOLDER, "Добавить путь", false, idle).clicked() {
                let trimmed = app.manual_path_input.trim().to_string();
                if !trimmed.is_empty() {
                    app.manual_path_input.clear();
                    app.send(WorkerCmd::AddPath(PathBuf::from(trimmed)));
                }
            }
        });
    });

    ui.add_space(10.0);

    // Logs
    widgets::card_frame(colors).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(widgets::icon_text(widgets::LOG, "Журнал", colors.text));
        if let Some(snap) = &app.status {
            if snap.logs.is_empty() {
                ui.label(egui::RichText::new("Записей пока нет.").small().color(colors.muted));
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("log-scroll")
                    .max_height(140.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in &snap.logs {
                            ui.label(egui::RichText::new(line).monospace().small());
                        }
                    });
            }
        }
    });
}

pub fn run() -> Result<(), String> {
    let options_for = |renderer: eframe::Renderer| eframe::NativeOptions {
        viewport: {
            let mut vp = egui::ViewportBuilder::default()
                .with_inner_size([WIN_W, WIN_H])
                .with_min_inner_size([620.0, 520.0])
                .with_title("Antigravity Proxy");
            if let Some(ico) = icon::window_icon() {
                vp = vp.with_icon(ico);
            }
            vp
        },
        renderer,
        ..Default::default()
    };

    let mut failures = Vec::new();
    for renderer in [eframe::Renderer::Wgpu, eframe::Renderer::Glow] {
        match eframe::run_native(
            "Antigravity Proxy",
            options_for(renderer),
            Box::new(|cc| Ok(Box::new(App::new(cc)))),
        ) {
            Ok(()) => return Ok(()),
            Err(e) => failures.push(format!("{renderer:?}: {e}")),
        }
    }
    Err(format!("не удалось открыть окно ({})", failures.join("; ")))
}
