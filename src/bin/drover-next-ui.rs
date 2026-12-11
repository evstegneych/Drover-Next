#![cfg_attr(not(test), windows_subsystem = "windows")]
use drover_next::locale::{Language, tr};
use drover_next::tr_format;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use drover_next::dashboard::{DiscordClient, import_proxy, proxy_address};
use drover_next::engine::{self, ServiceStatus, Snapshot};
use drover_next::proxy::{Credentials, Protocol, Proxy};
use drover_next::windows_status::{apps_use_light_theme, running_discord, system_proxy};
use egui::{
    Align, Color32, Frame, Id, Layout, Pos2, Rect, RichText, Sense, Ui, ViewportCommand, vec2,
};

#[path = "drover-next-ui/admin.rs"]
mod admin;
#[path = "drover-next-ui/appearance.rs"]
mod appearance;
#[path = "drover-next-ui/desktop.rs"]
mod desktop;
#[path = "drover-next-ui/diagnostic_window.rs"]
mod diagnostic_window;
#[path = "drover-next-ui/raster.rs"]
mod raster;
use admin::{Action, show_error};
use appearance::{ButtonTone, DARK, Icon, LIGHT, Paint};
use diagnostic_window::DiagnosticWindow;

const MAIN_WINDOW_TITLE: &str = "Drover Next";
const SIZE: [f32; 2] = [598., 610.];

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if matches!(args.as_slice(),[arg] if arg=="--relay-service") {
        if engine::dispatch().is_err() {
            std::process::exit(1);
        }
        return;
    }
    Language::load();
    if args.first().is_some_and(|arg| arg == "--service-action") {
        if let Err(e) = admin::elevated_entry(&args[1..]) {
            show_error(&format!("{e:#}"));
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = desktop::run() {
        show_error(&format!("{e:#}"));
    }
}

struct Form {
    host: String,
    port: String,
    protocol: Protocol,
    login: String,
    password: String,
}

impl From<Proxy> for Form {
    fn from(proxy: Proxy) -> Self {
        let (login, password) = proxy
            .credentials
            .map(|c| (c.user, c.password))
            .unwrap_or_default();
        Self {
            host: proxy.endpoint.ip().to_string(),
            port: proxy.endpoint.port().to_string(),
            protocol: proxy.protocol,
            login,
            password,
        }
    }
}
impl Form {
    fn proxy(&self) -> Result<Proxy> {
        let endpoint = proxy_address(&self.host, &self.port)?;
        let credentials =
            (!self.login.is_empty() || !self.password.is_empty()).then(|| Credentials {
                user: self.login.clone(),
                password: self.password.clone(),
            });
        let proxy = Proxy {
            endpoint,
            protocol: self.protocol,
            credentials,
        };
        proxy.validate()?;
        Ok(proxy)
    }
}

struct Panel {
    form: Form,
    snapshot: Snapshot,
    clients: Result<Vec<DiscordClient>>,
    updated: Instant,
    job: Option<Receiver<Result<&'static str>>>,
    pending: &'static str,
    feedback: Option<(String, bool)>,
    system_light: bool,
    theme_override: Option<bool>,
    painted_light: Option<bool>,
    language: Language,
    manage: bool,
    confirm_remove: bool,
    remove_engine: bool,
    open_diagnostics: bool,
    diagnostics: Option<DiagnosticWindow>,
}

impl Panel {
    fn new() -> Self {
        let snapshot = discord_root().and_then(|root| Snapshot::load(&root));
        let feedback = snapshot
            .as_ref()
            .err()
            .map(|error| (format!("{error:#}"), true));
        let snapshot = snapshot.unwrap_or_default();
        let proxy = snapshot
            .proxy
            .clone()
            .or_else(|| {
                system_proxy()
                    .ok()
                    .flatten()
                    .and_then(|s| import_proxy(&s).ok())
            })
            .unwrap_or_else(|| Proxy::socks(engine::DEFAULT_PROXY.parse().unwrap()));
        Self {
            form: proxy.into(),
            snapshot,
            clients: running_discord(),
            updated: Instant::now(),
            job: None,
            pending: "",
            feedback,
            system_light: apps_use_light_theme().unwrap_or(true),
            theme_override: None,
            painted_light: None,
            language: Language::load(),
            manage: false,
            confirm_remove: false,
            remove_engine: false,
            open_diagnostics: false,
            diagnostics: None,
        }
    }

    fn refresh(&mut self) {
        self.updated = Instant::now();
        self.system_light = apps_use_light_theme().unwrap_or(self.system_light);
        self.clients = running_discord();
        match discord_root().and_then(|r| Snapshot::load(&r)) {
            Ok(snapshot) => {
                let clean = self.form.proxy().ok().as_ref() == self.snapshot.proxy.as_ref();
                if clean
                    && self.snapshot.proxy != snapshot.proxy
                    && let Some(proxy) = &snapshot.proxy
                {
                    self.form = proxy.clone().into();
                }
                self.snapshot = snapshot;
            }
            Err(e) => {
                self.snapshot.status = ServiceStatus::Unknown;
                self.feedback = Some((format!("{e:#}"), true));
            }
        }
    }

    fn command(&mut self, ctx: &egui::Context, action: Action) {
        if self.job.is_some() {
            return;
        }
        self.pending = action.pending();
        self.feedback = None;
        let (send, recv) = mpsc::channel();
        self.job = Some(recv);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(admin::run(action));
            ctx.request_repaint();
        });
    }

    fn collect(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!(tr(
                "Команда не завершилась",
                "Command did not finish"
            ))),
        };
        self.job = None;
        if result.is_err() {
            self.confirm_remove = false;
        }
        if result.is_ok() && self.confirm_remove {
            if Language::System.save().is_ok() {
                self.language = Language::System;
            }
            self.form = Proxy::socks(engine::DEFAULT_PROXY.parse().unwrap()).into();
            self.confirm_remove = false;
            self.remove_engine = false;
            self.manage = false;
            self.diagnostics = None;
        }
        self.refresh();
        self.feedback = Some(match result {
            Ok(m) => (m.into(), false),
            Err(e) => (format!("{e:#}"), true),
        });
    }

    fn light(&self) -> bool {
        self.theme_override.unwrap_or(self.system_light)
    }
    fn paint(&self) -> Paint {
        if self.light() { LIGHT } else { DARK }
    }
    fn draw(&mut self, ctx: &egui::Context) {
        self.collect();
        let interval = if self.job.is_some() {
            Duration::from_secs(1)
        } else if ctx.input(|i| i.focused) {
            Duration::from_secs(8)
        } else {
            Duration::from_secs(45)
        };
        if self.updated.elapsed() >= interval && self.job.is_none() {
            self.refresh();
        }
        ctx.request_repaint_after(if self.job.is_some() {
            interval
        } else {
            interval.saturating_sub(self.updated.elapsed()) + Duration::from_millis(25)
        });
        let paint = self.paint();
        if self.painted_light != Some(!paint.dark) {
            appearance::apply_style(ctx, paint);
            self.painted_light = Some(!paint.dark);
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                appearance::surface(ui.painter(), rect, 0, paint.shell, Color32::TRANSPARENT);
                self.title_bar(ui, rect, paint, !paint.dark);
                if self.manage {
                    self.management(ui, rect, paint);
                } else {
                    self.content(ui, rect, paint);
                }
            });
    }

    fn title_bar(&mut self, ui: &mut Ui, window: Rect, paint: Paint, light: bool) {
        let rect = relative(window, 0.0, 0.0, window.width(), 69.0);
        appearance::surface(ui.painter(), rect, 0, paint.title, Color32::TRANSPARENT);
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            egui::Stroke::new(1_f32, paint.edge),
        );
        let drag = ui.interact(
            relative(rect, 5.0, 5.0, rect.width() - 276.0, 59.0),
            Id::new("window_drag"),
            Sense::drag(),
        );
        if drag.is_pointer_button_down_on() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        appearance::logo(ui.painter(), relative(rect, 23.0, 15.0, 40.0, 40.0), paint);
        label(
            ui,
            relative(rect, 76.0, 12.0, 190.0, 26.0),
            "Drover Next",
            19.0,
            true,
            paint.text,
        );
        label(
            ui,
            relative(rect, 77.0, 37.0, 188.0, 20.0),
            tr(
                concat!("Прокси для Discord · ", env!("CARGO_PKG_VERSION")),
                concat!("Discord proxy · ", env!("CARGO_PKG_VERSION")),
            ),
            12.8,
            false,
            paint.muted,
        );

        let settings = relative(rect, rect.width() - 274.0, 16.0, 36.0, 37.0);
        if appearance::icon_button(
            ui,
            settings,
            Icon::Gear,
            tr("Настройки приложения", "App settings"),
            paint.icon,
            paint.separator,
        )
        .on_hover_text(tr("Настройки и удаление", "Settings and removal"))
        .clicked()
            && self.job.is_none()
        {
            self.manage = !self.manage;
            self.confirm_remove = false;
        }
        let x = rect.width() - 229.0;
        let toggles = relative(rect, x, 18.5, 97.0, 33.0);
        ui.painter().rect_filled(toggles, 17, paint.field);
        ui.painter().rect_stroke(
            toggles,
            17,
            egui::Stroke::new(1.0_f32, paint.edge),
            egui::StrokeKind::Inside,
        );
        for (index, (theme, symbol, hint)) in [
            (false, Icon::Moon, tr("Тёмная тема", "Dark theme")),
            (true, Icon::Sun, tr("Светлая тема", "Light theme")),
        ]
        .into_iter()
        .enumerate()
        {
            let pill = relative(rect, x + index as f32 * 46.0 + 1.5, 20.0, 47.0, 30.0);
            if light == theme {
                appearance::surface(
                    ui.painter(),
                    pill,
                    15,
                    if light { paint.primary } else { paint.auto },
                    paint.client_edge,
                );
            }
            let color = if light == theme {
                Color32::WHITE
            } else {
                paint.muted
            };
            if appearance::icon_button(ui, pill, symbol, hint, color, Color32::TRANSPARENT)
                .on_hover_text(tr_format!(
                    "{hint}. Повторное нажатие возвращает тему Windows.",
                    "{hint}. Click again to use the Windows theme."
                ))
                .clicked()
            {
                self.theme_override = (self.theme_override != Some(theme)).then_some(theme);
            }
        }
        ui.painter().vline(
            rect.right() - 113.0,
            (rect.top() + 24.0)..=(rect.top() + 46.0),
            egui::Stroke::new(1.0_f32, paint.separator),
        );
        window_buttons(ui, rect, paint);
    }

    fn content(&mut self, ui: &mut Ui, window: Rect, p: Paint) {
        let busy = self.job.is_some();
        let active = self.snapshot.running();
        let repair = self.snapshot.repair;
        let width = window.width() - 44.;
        let banner = relative(window, 22., 88., width, 92.);
        let ok = active && !repair;
        let (state, color, icon) = match self.snapshot.status {
            ServiceStatus::Running { .. } if repair => (
                tr("Обновление правила", "Rule update available"),
                p.amber,
                Icon::Layers,
            ),
            ServiceStatus::Running { .. } => {
                (tr("Прокси включён", "Proxy enabled"), p.green, Icon::Check)
            }
            ServiceStatus::Transitioning => (
                tr("Меняем настройки", "Updating settings"),
                p.blue,
                Icon::Layers,
            ),
            ServiceStatus::Unknown => (
                tr("Статус недоступен", "Status unavailable"),
                p.error,
                Icon::Layers,
            ),
            _ => (tr("Прокси выключен", "Proxy disabled"), p.muted, Icon::Stop),
        };
        let client = match self.clients.as_deref() {
            Ok([]) => tr("Discord закрыт", "Discord is closed"),
            Ok([DiscordClient::Phoenix]) => tr("Discord Phoenix открыт", "Discord Phoenix is open"),
            Ok([_]) => tr("Discord открыт", "Discord is open"),
            Ok(_) => tr("Discord и Phoenix открыты", "Discord and Phoenix are open"),
            Err(_) => tr("Не видим состояние Discord", "Discord status unavailable"),
        };
        appearance::surface(
            ui.painter(),
            banner,
            17,
            if ok { p.service } else { p.client },
            if ok { p.service_edge } else { p.client_edge },
        );
        let center = banner.min + vec2(42., 46.);
        ui.painter()
            .circle_filled(center, 22., color.gamma_multiply(0.13));
        appearance::icon(ui.painter(), center, 25., icon, color);
        label(
            ui,
            relative(banner, 80., 16., width - 266., 31.),
            state,
            21.,
            true,
            p.text,
        );
        label(
            ui,
            relative(banner, 81., 49., width - 267., 23.),
            client,
            13.7,
            false,
            p.muted,
        );
        let requested = appearance::action(
            ui,
            relative(banner, width - 177., 25., 157., 42.),
            tr("Диагностика", "Diagnostics"),
            Icon::Signal,
            ButtonTone::Normal,
            !busy,
            p,
        )
        .clicked();

        let card = relative(window, 22., 196., width, 307.);
        appearance::surface(ui.painter(), card, 17, p.panel, p.edge);
        let inner = width - 44.;
        label(
            ui,
            relative(card, 22., 16., 248., 36.),
            tr("Настройки прокси", "Proxy settings"),
            19.,
            true,
            p.text,
        );
        if appearance::action(
            ui,
            relative(card, width - 173., 16., 151., 35.),
            tr("Из Windows", "Use Windows"),
            Icon::Bolt,
            ButtonTone::Auto,
            !busy,
            p,
        )
        .on_hover_text(tr(
            "Вставить системный адрес. Проверь тип прокси перед сохранением.",
            "Fill in the Windows proxy address. Check the proxy type before saving.",
        ))
        .clicked()
        {
            self.feedback = Some(
                match system_proxy().and_then(|v| {
                    import_proxy(&v.context(tr(
                        "В Windows не указан прокси",
                        "No Windows proxy configured",
                    ))?)
                }) {
                    Ok(proxy) => {
                        self.form = proxy.into();
                        (
                            tr(
                                "Адрес из Windows. Проверь тип прокси.",
                                "Address from Windows. Check the proxy type.",
                            )
                            .into(),
                            false,
                        )
                    }
                    Err(e) => (e.to_string(), true),
                },
            );
        }
        let mut endpoint_changed = false;
        let track = relative(card, 22., 66., 215., 37.);
        ui.painter().rect_filled(track, 10, p.field);
        ui.painter().rect_stroke(
            track,
            10,
            egui::Stroke::new(1_f32, p.edge),
            egui::StrokeKind::Inside,
        );
        for (i, protocol) in [Protocol::Socks5, Protocol::Http].into_iter().enumerate() {
            let selected = self.form.protocol == protocol;
            let rect = relative(track, 3. + i as f32 * 105., 3., 104., 31.);
            if choice(ui, rect, protocol.label(), selected, !busy, p) && !selected {
                self.form.protocol = protocol;
                endpoint_changed = true;
            }
        }
        let http = self.form.protocol == Protocol::Http;
        label(
            ui,
            relative(card, 254., 68., width - 270., 32.),
            if http {
                tr(
                    "Только чат и медиа, без голоса",
                    "Chat and media only, no voice",
                )
            } else {
                tr("Для чата, медиа и голоса", "Chat, media and voice")
            },
            13.2,
            false,
            if http { p.amber } else { p.muted },
        );
        let fields = |x, y, w| relative(card, 22. + x, y, w, 40.);
        let half = (inner - 15.) / 2.;
        let host_width = inner - 142.;
        for (x, w, y, title) in [
            (0., host_width, 115., tr("IP-адрес", "IP address")),
            (host_width + 15., 127., 115., tr("Порт", "Port")),
            (0., half, 192., tr("Логин", "Username")),
            (half + 15., half, 192., tr("Пароль", "Password")),
        ] {
            label(
                ui,
                relative(card, 22. + x, y, w, 21.),
                title,
                13.6,
                true,
                p.muted,
            );
        }
        if field(
            ui,
            fields(0., 141., host_width),
            tr("IP-адрес", "IP address"),
            &mut self.form.host,
            "127.0.0.1",
            false,
            busy,
            p,
        ) {
            endpoint_changed = true;
            if let Ok(addr) = self.form.host.trim().parse::<std::net::SocketAddr>() {
                self.form.host = addr.ip().to_string();
                self.form.port = addr.port().to_string();
            }
        }
        endpoint_changed |= field(
            ui,
            fields(host_width + 15., 141., 127.),
            tr("Порт", "Port"),
            &mut self.form.port,
            "10808",
            false,
            busy,
            p,
        );
        if endpoint_changed {
            // Never silently send a saved password to a different server.
            self.feedback = None;
            if !self.form.password.is_empty() {
                self.form.password.clear();
                self.feedback = Some((
                    tr(
                        "Для нового адреса введи пароль заново.",
                        "Re-enter your password for the new address.",
                    )
                    .into(),
                    false,
                ));
            }
        }
        let user_changed = field(
            ui,
            fields(0., 218., half),
            tr("Логин", "Username"),
            &mut self.form.login,
            tr("Если нужен", "Optional"),
            false,
            busy,
            p,
        );
        let pass_changed = field(
            ui,
            fields(half + 15., 218., half),
            tr("Пароль", "Password"),
            &mut self.form.password,
            tr("Если нужен", "Optional"),
            true,
            busy,
            p,
        );
        if user_changed || pass_changed {
            self.feedback = None;
        }
        let proxy = self.form.proxy();
        let changed = proxy
            .as_ref()
            .is_ok_and(|v| Some(v) != self.snapshot.proxy.as_ref());
        if requested {
            if let Ok(target) = &proxy {
                if self
                    .diagnostics
                    .as_ref()
                    .is_none_or(|d| d.proxy() != target)
                {
                    self.diagnostics = Some(DiagnosticWindow::new(target.clone()));
                }
                self.open_diagnostics = true;
            } else {
                self.feedback = Some((
                    tr(
                        "Проверь адрес и данные для входа.",
                        "Check the address and sign-in details.",
                    )
                    .into(),
                    true,
                ));
            }
        }
        let hint = if busy {
            (self.pending, p.blue)
        } else if let Some((s, true)) = &self.feedback {
            (s.as_str(), p.error)
        } else if proxy.is_err() {
            (
                tr(
                    "Проверь адрес, порт и данные для входа.",
                    "Check the address, port and sign-in details.",
                ),
                p.error,
            )
        } else if let Some((s, false)) = &self.feedback {
            (s.as_str(), p.blue)
        } else if active && repair && !changed {
            (
                tr(
                    "Нажми «Обновить», чтобы видеть голосовой трафик Discord.",
                    "Click Update to see Discord voice traffic.",
                ),
                p.amber,
            )
        } else if self.form.password.is_empty() {
            (
                tr(
                    "Оставь логин и пароль пустыми, если прокси не требует входа.",
                    "Leave both fields blank if your proxy does not require sign-in.",
                ),
                p.muted,
            )
        } else if proxy.as_ref().is_ok_and(|v| !v.endpoint.ip().is_loopback()) {
            (
                tr(
                    "При входе на удалённый прокси пароль передаётся без шифрования.",
                    "Your password travels unencrypted to the remote proxy.",
                ),
                p.amber,
            )
        } else {
            (
                tr(
                    "На этом ПК пароль хранится в зашифрованном виде.",
                    "Windows encrypts your saved password on this PC.",
                ),
                p.muted,
            )
        };
        let detail = proxy
            .as_ref()
            .err()
            .map_or_else(|| hint.0.to_owned(), ToString::to_string);
        label(
            ui,
            relative(card, 22., 267., inner, 24.),
            &detail,
            12.9,
            false,
            hint.1,
        )
        .on_hover_text(&detail);
        let row = relative(window, 22., 519., width, 68.);
        let action = relative(row, width - 187., 10., 187., 48.);
        let ready = !busy
            && !matches!(
                self.snapshot.status,
                ServiceStatus::Transitioning | ServiceStatus::Unknown
            );
        let pending = active && (changed || repair || proxy.is_err());
        let can_save =
            !active && changed && !matches!(self.snapshot.status, ServiceStatus::Missing);
        if pending {
            if appearance::action(
                ui,
                relative(row, 0., 10., 160., 48.),
                tr("Отключить", "Disable"),
                Icon::Stop,
                ButtonTone::Normal,
                ready,
                p,
            )
            .clicked()
            {
                self.command(ui.ctx(), Action::Disable);
            }
            if (changed || proxy.is_err())
                && let Some(proxy) = &self.snapshot.proxy
                && choice(
                    ui,
                    relative(row, 176., 18., 140., 32.),
                    tr("Отменить", "Undo"),
                    false,
                    !busy,
                    p,
                )
            {
                self.form = proxy.clone().into();
                self.feedback = None;
                return;
            }
        } else if can_save {
            if appearance::action(
                ui,
                relative(row, 0., 10., 160., 48.),
                tr("Сохранить", "Save"),
                Icon::Check,
                ButtonTone::Normal,
                ready,
                p,
            )
            .on_hover_text(tr(
                "Сохранить адрес без включения прокси",
                "Save this address without enabling the proxy",
            ))
            .clicked()
                && let Ok(value) = &proxy
            {
                self.command(ui.ctx(), Action::Save(value.clone(), false));
            }
        } else {
            let summary = self
                .snapshot
                .proxy
                .as_ref()
                .map(|v| format!("{}  ·  {}", v.protocol.label(), v.endpoint))
                .unwrap_or_else(|| {
                    tr(
                        "Windows запросит подтверждение",
                        "Windows will ask for permission",
                    )
                    .into()
                });
            label(
                ui,
                relative(row, 1., 10., width - 203., 22.),
                if active {
                    tr("Текущая настройка", "Current settings")
                } else if self.snapshot.proxy.is_some() {
                    tr("Сохранено", "Saved")
                } else {
                    tr("Первое подключение", "First connection")
                },
                12.6,
                false,
                p.muted,
            );
            label(
                ui,
                relative(row, 1., 32., width - 203., 26.),
                &summary,
                14.4,
                true,
                p.text,
            )
            .on_hover_text(&summary);
        }
        if active && !pending {
            if appearance::action(
                ui,
                action,
                tr("Отключить", "Disable"),
                Icon::Stop,
                ButtonTone::Normal,
                ready,
                p,
            )
            .clicked()
            {
                self.command(ui.ctx(), Action::Disable);
            }
        } else if appearance::action(
            ui,
            action,
            if active {
                if repair {
                    tr("Обновить", "Update")
                } else {
                    tr("Применить", "Apply")
                }
            } else {
                tr("Включить", "Enable")
            },
            if active { Icon::Check } else { Icon::Play },
            ButtonTone::Primary,
            ready && proxy.is_ok(),
            p,
        )
        .clicked()
            && let Ok(proxy) = proxy
        {
            self.command(ui.ctx(), Action::Save(proxy, !active));
        }
    }

    fn management(&mut self, ui: &mut Ui, window: Rect, p: Paint) {
        let busy = self.job.is_some();
        let width = window.width() - 44.;
        let area = relative(window, 22., 83., width, 462.);
        appearance::surface(ui.painter(), area, 17, p.panel, p.edge);
        label(
            ui,
            relative(area, 24., 18., width - 48., 32.),
            tr("Управление приложением", "Settings"),
            20.,
            true,
            p.text,
        );
        label(
            ui,
            relative(area, 24., 59., 151., 38.),
            tr("Язык / Language", "Language / Язык"),
            14.,
            true,
            p.text,
        );
        let track = relative(area, 178., 59., width - 202., 38.);
        ui.painter().rect_filled(track, 11, p.field);
        ui.painter().rect_stroke(
            track,
            11,
            egui::Stroke::new(1_f32, p.edge),
            egui::StrokeKind::Inside,
        );
        let part = (track.width() - 6.) / 3.;
        for (i, (language, title)) in [
            (Language::System, tr("Системный", "System")),
            (Language::Russian, "Русский"),
            (Language::English, "English"),
        ]
        .into_iter()
        .enumerate()
        {
            let slot = relative(track, 3. + i as f32 * part, 3., part, 32.);
            if choice(ui, slot, title, self.language == language, !busy, p)
                && language != self.language
            {
                self.confirm_remove = false;
                self.remove_engine = false;
                if language.save().is_ok() {
                    self.language = language;
                    self.feedback = None;
                } else {
                    self.feedback = Some((
                        tr(
                            "Не удалось сохранить язык",
                            "Could not save your language preference",
                        )
                        .into(),
                        true,
                    ));
                }
                ui.ctx().request_repaint();
            }
        }
        ui.painter().hline(
            area.left() + 24. ..=area.right() - 24.,
            area.top() + 116.,
            egui::Stroke::new(1_f32, p.edge),
        );
        label(
            ui,
            relative(area, 24., 130., width - 48., 25.),
            tr("Удаление", "Uninstall"),
            16.,
            true,
            p.text,
        );
        label(
            ui,
            relative(area, 24., 161., width - 48., 23.),
            tr(
                "Удалятся служба Drover, настройки и правило для Discord.",
                "This removes the Drover service, settings and Discord rule.",
            ),
            13.7,
            false,
            p.muted,
        );
        label(
            ui,
            relative(area, 24., 186., width - 48., 23.),
            tr(
                "Сам файл приложения можно удалить после закрытия окна.",
                "Close the window before deleting the downloaded app file.",
            ),
            13.7,
            false,
            p.muted,
        );
        let engine_allowed = self.snapshot.rule && !self.snapshot.shared;
        if !engine_allowed {
            self.remove_engine = false;
        }
        toggle(
            ui,
            relative(area, 24., 222., width - 48., 34.),
            tr("Также удалить ProxiFyre", "Also uninstall ProxiFyre"),
            &mut self.remove_engine,
            engine_allowed && !busy && !self.confirm_remove,
            p,
        );
        let explanation = if self.snapshot.shared {
            tr(
                "У ProxiFyre есть другие правила. Они останутся на месте.",
                "Other ProxiFyre rules will stay in place.",
            )
        } else {
            tr(
                "Общий сетевой драйвер и компоненты Windows останутся.",
                "The shared network driver and Windows components will stay installed.",
            )
        };
        label(
            ui,
            relative(area, 24., 261., width - 48., 25.),
            explanation,
            13.,
            false,
            p.muted,
        );
        if appearance::action(
            ui,
            relative(area, 24., 299., 253., 38.),
            tr("Приложения Windows", "Windows apps"),
            Icon::Layers,
            ButtonTone::Auto,
            !busy,
            p,
        )
        .on_hover_text(tr(
            "Здесь можно отдельно удалить Windows Packet Filter, если он больше нигде не нужен.",
            "Remove Windows Packet Filter here only if no other application needs it.",
        ))
        .clicked()
        {
            open_apps();
        }
        let note = if busy {
            self.pending
        } else if self.confirm_remove {
            tr(
                "Подтвердить удаление? Проксирование Discord остановится.",
                "Uninstall now? This will stop proxying Discord.",
            )
        } else if let Some((msg, true)) = &self.feedback {
            msg
        } else {
            tr(
                "Для удаления потребуется подтверждение Windows.",
                "Windows will ask for permission to uninstall.",
            )
        };
        label(
            ui,
            relative(area, 24., 352., width - 48., 28.),
            note,
            13.5,
            false,
            if self.confirm_remove {
                p.error
            } else {
                p.muted
            },
        )
        .on_hover_text(note);
        if appearance::action(
            ui,
            relative(area, 24., 392., 216., 42.),
            if self.confirm_remove {
                tr("Да, удалить", "Yes, uninstall")
            } else {
                tr("Удалить Drover", "Uninstall Drover")
            },
            Icon::Stop,
            ButtonTone::Normal,
            !busy && (self.snapshot.rule || self.snapshot.installed),
            p,
        )
        .clicked()
        {
            if self.confirm_remove {
                self.command(ui.ctx(), Action::Uninstall(self.remove_engine));
            } else {
                self.confirm_remove = true;
            }
        }
        if appearance::action(
            ui,
            relative(window, 22., 557., 172., 39.),
            if self.confirm_remove {
                tr("Отмена", "Cancel")
            } else {
                tr("Назад", "Back")
            },
            Icon::Back,
            ButtonTone::Normal,
            !busy,
            p,
        )
        .clicked()
        {
            self.manage = false;
            self.confirm_remove = false;
            self.remove_engine = false;
        }
    }
}

fn open_apps() {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows_sys::core::w;
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("open"),
            w!("ms-settings:appsfeatures"),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn choice(ui: &mut Ui, rect: Rect, title: &str, selected: bool, enabled: bool, p: Paint) -> bool {
    let response = ui
        .new_child(egui::UiBuilder::new().max_rect(rect))
        .add_enabled(
            enabled,
            egui::Button::new(RichText::new(title).color(Color32::TRANSPARENT))
                .frame(false)
                .min_size(rect.size())
                .selected(false),
        );
    if selected {
        appearance::surface(ui.painter(), rect, 8, p.primary, Color32::TRANSPARENT);
    } else if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 8, p.separator);
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        title,
        appearance::font(13.7, true),
        if selected { Color32::WHITE } else { p.muted },
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn toggle(ui: &mut Ui, rect: Rect, title: &str, value: &mut bool, enabled: bool, p: Paint) {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.add_enabled(
        enabled,
        egui::Checkbox::new(
            value,
            RichText::new(title)
                .font(appearance::font(14., true))
                .color(p.text),
        ),
    );
}

#[allow(clippy::too_many_arguments)]
fn field(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    value: &mut String,
    hint: &str,
    secret: bool,
    busy: bool,
    p: Paint,
) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child
        .add_enabled_ui(!busy, |ui| {
            ui.add_sized(
                rect.size(),
                egui::TextEdit::singleline(value)
                    .id_salt(id)
                    .hint_text(RichText::new(hint).color(p.muted.gamma_multiply(0.76)))
                    .font(appearance::font(15.8, false))
                    .password(secret)
                    .background_color(p.field)
                    .margin(egui::Margin::symmetric(12, 9))
                    .char_limit(512),
            )
            .changed()
        })
        .inner
}

fn window_buttons(ui: &Ui, rect: Rect, paint: Paint) {
    for (index, (symbol, hint, command)) in [
        (
            Icon::Minimize,
            tr("Свернуть", "Minimize"),
            ViewportCommand::Minimized(true),
        ),
        (Icon::Close, tr("Закрыть", "Close"), ViewportCommand::Close),
    ]
    .into_iter()
    .enumerate()
    {
        let control = relative(
            rect,
            rect.width() - 102.0 + index as f32 * 47.0,
            13.0,
            42.0,
            42.0,
        );
        let hover = if index == 1 {
            Color32::from_rgba_unmultiplied(234, 63, 81, 82)
        } else {
            paint.separator
        };
        if appearance::icon_button(ui, control, symbol, hint, paint.text, hover)
            .on_hover_text(hint)
            .clicked()
        {
            ui.ctx().send_viewport_cmd(command);
        }
    }
}

fn relative(rect: Rect, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(rect.min + vec2(x, y), vec2(w, h))
}

fn label(
    ui: &mut Ui,
    rect: Rect,
    value: &str,
    size: f32,
    bold: bool,
    color: Color32,
) -> egui::Response {
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    )
    .add(
        egui::Label::new(
            RichText::new(value)
                .font(appearance::font(size, bold))
                .color(color),
        )
        .truncate(),
    )
}

fn dot(ui: &Ui, at: Pos2, radius: f32, color: Color32, illuminated: bool) {
    if illuminated {
        ui.painter()
            .circle_filled(at, radius + 3.3, color.gamma_multiply(0.15));
    }
    ui.painter().circle_filled(at, radius, color);
}

fn latency(delay: Duration) -> String {
    if delay < Duration::from_millis(1) {
        tr("<1 мс", "<1 ms").into()
    } else {
        tr_format!("{} мс", "{} ms", delay.as_millis())
    }
}

fn discord_root() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("LOCALAPPDATA").context(tr(
        "Не найден локальный каталог пользователя",
        "Could not find the local user directory",
    ))?)
    .join("Discord"))
}
