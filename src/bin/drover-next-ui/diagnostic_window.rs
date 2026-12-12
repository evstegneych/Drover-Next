use super::appearance::{self, ButtonTone, Icon, Paint};
use super::journal::{Event, Journal, Outcome};
use super::{discord_root, dot, label, latency, relative, window_buttons};
use drover_next::diagnostics::CHECKS;
use drover_next::locale::tr;
use drover_next::observation::{Live, SystemProxy};
use drover_next::proxy::{Protocol, Proxy};
use drover_next::tr_format;
use egui::{Color32, Context, Frame, Rect, Ui, ViewportCommand, vec2};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    mpsc::{self, Receiver},
};
use std::time::{Duration, Instant};

pub const SIZE: [f32; 2] = [630., 707.];
enum State {
    Pending,
    Ok(Duration),
    Error(String),
    Skipped,
    Blocked,
}
type Report = Result<Live, String>;

pub struct DiagnosticWindow {
    proxy: Proxy,
    states: [State; CHECKS.len()],
    tests: Option<Receiver<(usize, State)>>,
    stop: Arc<AtomicBool>,
    live: Option<Report>,
    reading: Option<Receiver<Report>>,
    due: Instant,
    style: Option<bool>,
}
impl Drop for DiagnosticWindow {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

impl DiagnosticWindow {
    pub fn new(proxy: Proxy) -> Self {
        Self {
            states: std::array::from_fn(|i| {
                if CHECKS[i].supported(proxy.protocol) {
                    State::Pending
                } else {
                    State::Skipped
                }
            }),
            proxy,
            tests: None,
            stop: Arc::new(AtomicBool::new(false)),
            live: None,
            reading: None,
            due: Instant::now(),
            style: None,
        }
    }
    pub fn proxy(&self) -> &Proxy {
        &self.proxy
    }
    fn start(&mut self, ctx: &Context) {
        let (send, results) = mpsc::channel();
        let ctx = ctx.clone();
        let proxy = self.proxy.clone();
        let stop = self.stop.clone();
        // Fail once on an invalid login rather than repeating bad credentials
        // in a burst for every diagnostic destination.
        std::thread::spawn(move || {
            let first = CHECKS[0].run(&proxy);
            let accepted = first.is_ok();
            let state = match first {
                Ok(d) => State::Ok(d),
                Err(e) => State::Error(format!("{e:#}")),
            };
            if send.send((0, state)).is_err() {
                return;
            }
            if !accepted {
                for (i, check) in CHECKS.iter().enumerate().skip(1) {
                    if check.supported(proxy.protocol) {
                        let _ = send.send((i, State::Blocked));
                    }
                }
                ctx.request_repaint();
                return;
            }
            ctx.request_repaint();
            let cursor = AtomicUsize::new(1);
            let run = || {
                while !stop.load(Relaxed) {
                    let i = cursor.fetch_add(1, Relaxed);
                    let Some(check) = CHECKS.get(i) else {
                        break;
                    };
                    if !check.supported(proxy.protocol) {
                        continue;
                    }
                    let state = match check.run(&proxy) {
                        Ok(d) => State::Ok(d),
                        Err(e) => State::Error(format!("{e:#}")),
                    };
                    if send.send((i, state)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            };
            std::thread::scope(|scope| {
                scope.spawn(run);
                scope.spawn(run);
                run();
            });
        });
        self.tests = Some(results);
    }
    fn update(&mut self, ctx: &Context, log: &mut Journal) {
        if self.tests.is_none() {
            log.push(Event::Diagnostics(self.proxy.protocol));
            for (i, state) in self.states.iter().enumerate() {
                if matches!(state, State::Skipped) {
                    log.push(Event::Check(i, Outcome::Skipped));
                }
            }
            self.start(ctx);
        }
        if let Some(results) = &self.tests {
            while let Ok((i, state)) = results.try_recv() {
                log.push(Event::Check(
                    i,
                    match &state {
                        State::Ok(_) => Outcome::Passed,
                        State::Error(_) => Outcome::Failed,
                        State::Blocked => Outcome::Blocked,
                        State::Skipped | State::Pending => Outcome::Skipped,
                    },
                ));
                self.states[i] = state;
            }
        }
        if let Some(rx) = &self.reading {
            match rx.try_recv() {
                Ok(report) => {
                    log.observe(report.as_ref().ok());
                    self.live = Some(report);
                    self.reading = None;
                    self.due = Instant::now() + Duration::from_secs(2);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.reading = None;
                    self.due = Instant::now() + Duration::from_secs(3);
                }
                _ => {}
            }
        }
        if self.reading.is_none() && Instant::now() >= self.due {
            let (send, recv) = mpsc::channel();
            self.reading = Some(recv);
            let ctx = ctx.clone();
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let report = discord_root()
                    .and_then(|root| Live::read(&root, &proxy))
                    .map_err(|e| format!("{e:#}"));
                let _ = send.send(report);
                ctx.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }

    pub fn draw(&mut self, ctx: &Context, p: Paint, log: &mut Journal) {
        self.update(ctx, log);
        if self.style != Some(p.dark) {
            appearance::apply_style(ctx, p);
            self.style = Some(p.dark);
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                appearance::surface(ui.painter(), rect, 0, p.shell, Color32::TRANSPARENT);
                let top = relative(rect, 0., 0., rect.width(), 65.);
                appearance::surface(ui.painter(), top, 0, p.title, Color32::TRANSPARENT);
                ui.painter().hline(
                    top.x_range(),
                    top.bottom(),
                    egui::Stroke::new(1_f32, p.edge),
                );
                let drag = ui.interact(
                    relative(top, 0., 0., top.width() - 116., top.height()),
                    ui.id().with("drag"),
                    egui::Sense::drag(),
                );
                if drag.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                appearance::logo(ui.painter(), relative(top, 23., 15., 36., 36.), p);
                label(
                    ui,
                    relative(top, 72., 13., 328.5, 37.),
                    tr("Диагностика", "Diagnostics"),
                    21.,
                    true,
                    p.text,
                );
                window_buttons(ui, top, p);
                self.body(ui, rect, p);
            });
    }

    fn body(&mut self, ui: &mut Ui, rect: Rect, p: Paint) {
        let width = rect.width() - 44.;
        let card = relative(rect, 22., 83., width, 204.);
        appearance::surface(ui.painter(), card, 16, p.panel, p.edge);
        label(
            ui,
            relative(card, 20., 10., 224., 30.),
            tr("Трафик Discord", "Discord traffic"),
            17.4,
            true,
            p.text,
        );
        let live = self.live.as_ref().and_then(|r| r.as_ref().ok());
        let different = live.is_some_and(|s| s.different);
        let limited = live.is_some_and(|s| s.limited);
        let target = live
            .and_then(|s| s.saved.map(|a| format!("{}  ·  {a}", s.protocol.label())))
            .unwrap_or_default();
        right(
            ui,
            relative(card, 216., 12., width - 238., 27.),
            &target,
            12.7,
            p.muted,
        );
        let lines = if let Some(live) = live {
            live_rows(live, p)
        } else {
            let error = self.live.as_ref().and_then(|r| r.as_ref().err());
            std::array::from_fn(|_| {
                Line::new(
                    if error.is_some() {
                        tr("Не удалось прочитать данные", "Could not read data")
                    } else {
                        tr("Проверяем…", "Checking…")
                    },
                    p.muted,
                    error.cloned().unwrap_or_default(),
                )
            })
        };
        for (i, (title, line)) in [
            tr("Подключение", "Connection"),
            tr("Голос", "Voice"),
            tr("Прокси Windows", "Windows proxy"),
        ]
        .into_iter()
        .zip(lines)
        .enumerate()
        {
            let row = relative(card, 16., 42. + i as f32 * 42., width - 32., 42.);
            divider(ui, row, p);
            dot(ui, row.min + vec2(10., 21.), 4., line.color, p.dark);
            label(
                ui,
                relative(row, 25., 6., 143., 30.),
                title,
                13.8,
                true,
                p.text,
            );
            label(
                ui,
                relative(row, 171., 6., row.width() - 176., 30.),
                &line.text,
                13.2,
                false,
                line.color,
            );
            ui.interact(row, ui.id().with(("live", i)), egui::Sense::hover())
                .on_hover_text(line.detail);
        }
        let totals = if let Some(stats) = live.and_then(|s| s.traffic) {
            let bytes = stats
                .sent
                .tcp_bytes
                .saturating_add(stats.received.tcp_bytes);
            let tcp = if bytes >= 1024 * 1024 {
                tr_format!("{:.1} МБ", "{:.1} MiB", bytes as f64 / 1048576.)
            } else if bytes >= 1024 {
                tr_format!("{:.1} КБ", "{:.1} KiB", bytes as f64 / 1024.)
            } else {
                tr_format!("{bytes} Б", "{bytes} B")
            };
            tr_format!(
                "Через Drover   ·   TCP {tcp}   ·   UDP отправлено {}   /   получено {}",
                "Via Drover   ·   TCP {tcp}   ·   UDP sent {}   /   received {}",
                grouped(stats.sent.udp_packets),
                grouped(stats.received.udp_packets)
            )
        } else {
            tr(
                "Счётчики доступны при включённой службе Drover",
                "Start the Drover service to see traffic counters",
            )
            .into()
        };
        let summary = relative(card, 16., 168., width - 32., 31.);
        divider(ui, summary, p);
        label(ui,relative(summary,5.,2.,summary.width()-10.,25.),&totals,12.4,false,p.muted)
            .on_hover_text(tr("С начала работы службы. Подключения Discord к системному прокси и тестовые запросы панели не входят в эти числа.", "Totals since the service started. Direct connections to the Windows proxy and the panel's own tests are excluded."));
        let done = self.states.iter().all(|s| !matches!(s, State::Pending));
        let passed = self
            .states
            .iter()
            .filter(|s| matches!(s, State::Ok(_)))
            .count();
        let total = self
            .states
            .iter()
            .filter(|s| !matches!(s, State::Skipped))
            .count();
        let heading = if done {
            tr_format!(
                "Проверки прокси   ·   {passed} из {total}",
                "Proxy checks   ·   {passed} of {total}"
            )
        } else {
            tr("Проверяем прокси…", "Checking proxy…").to_owned()
        };
        label(
            ui,
            relative(rect, 24., 300.5, 360., 27.),
            &heading,
            17.5,
            true,
            p.text,
        );
        let url = format!(
            "{}  ·  {}{}",
            self.proxy.protocol.label(),
            self.proxy.endpoint,
            if different {
                tr("  ·  не сохранён", "  ·  not saved")
            } else {
                ""
            }
        );
        label(
            ui,
            relative(rect, 25., 328.5, width - 162., 22.),
            &url,
            12.8,
            false,
            p.muted,
        )
        .on_hover_text(&url);
        if appearance::action(
            ui,
            relative(rect, rect.width() - 171., 306.5, 148., 39.),
            tr("Повторить", "Run again"),
            Icon::Bolt,
            ButtonTone::Auto,
            done,
            p,
        )
        .clicked()
        {
            self.stop.store(true, Relaxed);
            let mut next = Self::new(self.proxy.clone());
            next.style = self.style;
            next.live = self.live.take();
            *self = next;
            ui.ctx().request_repaint();
        }
        let panel = relative(rect, 22., 360.5, width, 285.);
        appearance::surface(ui.painter(), panel, 16, p.panel, p.edge);
        for (i, (check, state)) in CHECKS.iter().zip(&self.states).enumerate() {
            let row = relative(panel, 16., 6. + i as f32 * 39., width - 32., 39.);
            if i > 0 {
                divider(ui, row, p);
            }
            let protocol = if check.host.is_empty() {
                self.proxy.protocol.label()
            } else {
                check.transport
            };
            let (title, color, delay) = match state {
                State::Ok(d) => (tr("Доступно", "Available"), p.green, latency(*d)),
                State::Pending => (tr("Проверяем", "Checking"), p.muted, "…".into()),
                State::Error(_) if check.is_ipv6() => {
                    (tr("Нет IPv6", "No IPv6"), p.amber, "—".into())
                }
                State::Error(_) => (tr("Ошибка", "Failed"), p.error, "—".into()),
                State::Blocked => (tr("Пропуск", "Skipped"), p.muted, "—".into()),
                State::Skipped => (tr("Без UDP", "No UDP"), p.amber, "—".into()),
            };
            dot(ui, row.min + vec2(10., 19.5), 4., color, p.dark);
            label(
                ui,
                relative(row, 25., 5., 228., 29.),
                check.localized_title(),
                13.8,
                true,
                p.text,
            );
            label(
                ui,
                relative(row, 265., 5., 82., 29.),
                protocol,
                12.,
                false,
                p.muted,
            );
            label(
                ui,
                relative(row, 365., 5., 100., 29.),
                title,
                13.1,
                false,
                color,
            );
            right(
                ui,
                relative(row, row.width() - 90., 5., 85., 29.),
                &delay,
                13.2,
                p.text,
            );
            let destination = if check.is_ipv6() {
                tr(
                    "Cloudflare и резервный адрес Google · TLS по IPv6",
                    "Cloudflare with Google as a fallback · TLS over IPv6",
                )
                .into()
            } else if check.host.is_empty() {
                format!("{} · {}", self.proxy.endpoint, protocol)
            } else {
                format!("{} · {}", check.host, protocol)
            };
            let details = match state {
                State::Error(e) => format!("{destination}\n{e}"),
                State::Blocked => tr(
                    "Сначала проверь адрес и вход на прокси.",
                    "Check the proxy address and sign-in details first.",
                )
                .into(),
                State::Skipped => tr(
                    "Обычный HTTP CONNECT не передаёт UDP. Для голоса нужен SOCKS5.",
                    "Standard HTTP CONNECT does not carry UDP. Use SOCKS5 for voice.",
                )
                .into(),
                _ => destination,
            };
            ui.interact(row, ui.id().with(("check", i)), egui::Sense::hover())
                .on_hover_text(details);
        }
        let footer = if matches!(self.states[0], State::Error(_)) {
            tr(
                "Проверь адрес и данные для входа. Наведи курсор на ошибку для подробностей.",
                "Check the proxy address and sign-in details. Hover over the error for more information.",
            )
        } else if limited {
            tr(
                "В ProxiFyre есть исключения. Они могут повлиять на маршрут Discord.",
                "ProxiFyre exclusions may affect Discord traffic.",
            )
        } else if self.proxy.protocol == Protocol::Http {
            tr(
                "Для голосовых каналов переключись на SOCKS5 с поддержкой UDP.",
                "For voice channels, switch to a SOCKS5 proxy that supports UDP.",
            )
        } else if different {
            tr(
                "Сверху показан действующий маршрут. Ниже проверен адрес из формы.",
                "Live traffic uses the saved route. The checks below use the address in the form.",
            )
        } else if self
            .states
            .iter()
            .zip(CHECKS)
            .any(|(s, c)| matches!(s, State::Error(_)) && !c.is_ipv6())
        {
            tr(
                "Наведи курсор на строку с ошибкой, чтобы узнать причину.",
                "Hover over a failed check to see why it failed.",
            )
        } else if self
            .states
            .iter()
            .zip(CHECKS)
            .any(|(s, c)| matches!(s, State::Error(_)) && c.is_ipv6())
        {
            tr(
                "IPv6 недоступен. Если Discord работает по IPv4, ничего менять не нужно.",
                "IPv6 is unavailable. If Discord works over IPv4, no changes are needed.",
            )
        } else {
            tr(
                "Для проверки голоса присоединись к каналу и поговори. Звук не записывается.",
                "Join a voice channel and speak to test voice traffic. Audio is never recorded.",
            )
        };
        label(
            ui,
            relative(rect, 26., 654.5, width - 4., 32.),
            footer,
            12.9,
            false,
            p.muted,
        )
        .on_hover_text(footer);
    }
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn divider(ui: &Ui, row: Rect, p: Paint) {
    ui.painter()
        .hline(row.x_range(), row.top(), egui::Stroke::new(1_f32, p.edge));
}
fn right(ui: &Ui, rect: Rect, value: &str, size: f32, color: Color32) {
    let font = appearance::font(size, false);
    ui.painter().with_clip_rect(rect).text(
        rect.right_center(),
        egui::Align2::RIGHT_CENTER,
        value,
        font,
        color,
    );
}

struct Line {
    text: String,
    color: Color32,
    detail: String,
}
impl Line {
    fn new(text: impl Into<String>, color: Color32, detail: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color,
            detail: detail.into(),
        }
    }
}
fn live_rows(s: &Live, p: Paint) -> [Line; 3] {
    let t = s.traffic.unwrap_or_default();
    let recent = |age: Option<u64>| age.is_some_and(|a| a <= 15);
    let response = t.sent.tcp_bytes > 0 && t.received.tcp_bytes > 0;
    let exchange = response && recent(t.sent.tcp_age) && recent(t.received.tcp_age);
    let details = tr_format!(
        "Подключений Discord к адресу прокси: {}.\nЧерез правило папки Discord с запуска службы: отправлено {} Б, получено {} Б. Открыто туннелей: {}. Ошибок подключения: {}.\nВнешних адресов в таблице Windows: {}. При прозрачном перенаправлении Windows может показывать исходный адрес.",
        "Discord connections to the proxy address: {}.\nDiscord folder rule since startup: {} B sent, {} B received. Open tunnels: {}. Failed connections: {}.\nExternal addresses in Windows: {}. Transparent routing can leave the original destination visible.",
        s.sockets.to_proxy,
        t.sent.tcp_bytes,
        t.received.tcp_bytes,
        t.tcp_open,
        t.failures,
        s.sockets.external
    );
    let details = if s.limited {
        tr_format!(
            "{details}\nВ ProxiFyre есть исключения или включён обход локальной сети. Часть трафика может идти другим путём.",
            "{details}\nProxiFyre exclusions or LAN bypass are enabled. Some traffic may take another route."
        )
    } else {
        details
    };
    let connection = if s.unverified {
        Line::new(
            tr(
                "Не удалось проверить подпись",
                "Could not verify the signature",
            ),
            p.amber,
            tr(
                "Обнаружен неподтверждённый процесс Discord.",
                "A Discord process could not be verified.",
            ),
        )
    } else if s.other_install {
        Line::new(
            tr(
                "Запущена другая копия Discord",
                "Another Discord installation is running",
            ),
            p.amber,
            tr(
                "Выбери нужный Discord.exe в настройках и обнови правило.",
                "Choose the correct Discord.exe in Settings and update the rule.",
            ),
        )
    } else if !s.discord_open {
        Line::new(
            tr("Запусти Discord", "Open Discord"),
            p.muted,
            tr(
                "Ждём запуска Discord или Phoenix.",
                "Waiting for Discord or Phoenix to start.",
            ),
        )
    } else if s.sockets.to_other_system_proxy > 0 {
        Line::new(
            tr(
                "Discord подключён к другому прокси",
                "Discord is using another proxy",
            ),
            p.amber,
            details,
        )
    } else if s.running && exchange {
        Line::new(
            tr(
                "Есть обмен через прокси",
                "Traffic confirmed through the proxy",
            ),
            p.green,
            details,
        )
    } else if s.sockets.to_proxy > 0 {
        Line::new(
            tr_format!(
                "Подключений к адресу прокси: {}",
                "Connections to proxy address: {}",
                s.sockets.to_proxy
            ),
            p.green,
            details,
        )
    } else if !s.running {
        Line::new(
            tr("Прокси Drover выключен", "Drover proxy is off"),
            p.muted,
            details,
        )
    } else if s.needs_update {
        Line::new(
            tr(
                "Обнови настройки в главном окне",
                "Update settings in the main window",
            ),
            p.amber,
            details,
        )
    } else if s.traffic.is_none() {
        Line::new(
            tr("Нет данных от службы", "No service data"),
            p.amber,
            details,
        )
    } else if response {
        Line::new(
            tr(
                "Обмен был, новых данных пока нет",
                "Traffic seen earlier, currently idle",
            ),
            p.muted,
            details,
        )
    } else if t.failures > 0 {
        Line::new(
            tr(
                "Прокси не принял соединение",
                "Proxy rejected the connection",
            ),
            p.error,
            details,
        )
    } else {
        Line::new(
            tr(
                "Открой другой канал или чат",
                "Open a different channel or chat",
            ),
            p.muted,
            details,
        )
    };
    let udp = tr_format!(
        "Пакеты UDP с запуска службы: отправлено {}, получено {}.\nИз них с признаками голоса: отправлено {}, получено {}.\nУчитываются серии пакетов RTP в правиле Discord за последние 15 секунд. Это не проверка качества звука.",
        "UDP packets since startup: {} sent, {} received.\nLikely voice packets: {} sent, {} received.\nVoice status uses recent RTP sequences in the Discord rule over the last 15 seconds. It cannot measure audio quality.",
        t.sent.udp_packets,
        t.received.udp_packets,
        t.sent.voice_packets,
        t.received.voice_packets
    );
    let voice = if !s.running || !s.discord_open {
        Line::new(
            tr("Нет активного маршрута Discord", "No active Discord route"),
            p.muted,
            udp,
        )
    } else if s.protocol == Protocol::Http {
        Line::new(
            tr(
                "HTTP не передаёт голос по UDP",
                "HTTP does not carry UDP voice traffic",
            ),
            p.amber,
            udp,
        )
    } else if s.needs_update {
        Line::new(
            tr(
                "Нажми «Обновить» в главном окне",
                "Click Update in the main window",
            ),
            p.amber,
            tr(
                "Для проверки голосовых пакетов нужна служба Drover. Она устанавливается при обновлении правила.",
                "Voice detection requires the Drover service. Update the rule to install it.",
            ),
        )
    } else if s.traffic.is_none() {
        Line::new(tr("Нет данных от службы", "No service data"), p.muted, udp)
    } else {
        match (recent(t.sent.voice_age), recent(t.received.voice_age)) {
            (true, true) => Line::new(
                tr(
                    "Голосовые пакеты в обе стороны",
                    "Voice packets in both directions",
                ),
                p.green,
                udp,
            ),
            (true, false) => Line::new(
                tr("Видим только отправку голоса", "Outgoing voice only"),
                p.blue,
                udp,
            ),
            (false, true) => Line::new(
                tr("Видим только входящий голос", "Incoming voice only"),
                p.blue,
                udp,
            ),
            _ if t.sent.voice_packets > 0 || t.received.voice_packets > 0 => Line::new(
                tr(
                    "Голос был, сейчас нет активности",
                    "Voice detected earlier, currently idle",
                ),
                p.muted,
                udp,
            ),
            _ if recent(t.sent.udp_age) || recent(t.received.udp_age) => Line::new(
                tr(
                    "Есть UDP, голос пока не обнаружен",
                    "UDP active, no voice detected yet",
                ),
                p.blue,
                udp,
            ),
            _ => Line::new(
                tr(
                    "Зайди в голосовой канал и поговори",
                    "Join a voice channel and speak",
                ),
                p.muted,
                udp,
            ),
        }
    };
    let system = match s.system {
        SystemProxy::Off => Line::new(
            tr("Не задан", "Not configured"),
            p.muted,
            tr(
                "Статический прокси Windows выключен.",
                "The Windows static proxy is off.",
            ),
        ),
        SystemProxy::Same => Line::new(
            tr("Адрес совпадает", "Addresses match"),
            p.green,
            tr(
                "Discord может использовать системный HTTP-прокси на том же адресе. Такие соединения учтены отдельно от службы.",
                "Discord may use the Windows HTTP proxy at the same address. Those connections are counted separately from the service.",
            ),
        ),
        SystemProxy::Different(addr) => Line::new(
            tr(
                "Другой адрес, возможен конфликт",
                "Different address, possible conflict",
            ),
            p.amber,
            tr_format!(
                "В Windows указан также {addr}. Проверь, куда он ведёт. Drover не меняет настройки Windows.",
                "Windows also uses {addr}. Check the destination. Drover leaves Windows settings unchanged."
            ),
        ),
        SystemProxy::Dynamic => Line::new(
            tr(
                "Адрес выбирает сценарий Windows",
                "Windows uses a setup script",
            ),
            p.amber,
            tr(
                "Сценарий автоматической настройки может выбрать другой прокси.",
                "The automatic configuration script can select another proxy.",
            ),
        ),
        SystemProxy::Unknown => Line::new(
            tr("Не удалось сравнить адреса", "Could not compare addresses"),
            p.amber,
            tr(
                "Проверь системные настройки прокси Windows.",
                "Check the proxy settings in Windows.",
            ),
        ),
    };
    [connection, voice, system]
}

#[cfg(test)]
mod tests {
    use super::*;
    use drover_next::traffic::Traffic;

    #[test]
    fn no_voice_verdict_for_a_stun_reply_or_old_packets() {
        let p = appearance::LIGHT;
        let mut live = Live {
            running: true,
            discord_open: true,
            traffic: Some(Traffic::default()),
            ..Live::default()
        };
        let get = |s: &Live| live_rows(s, p)[1].text.clone();
        let stats = live.traffic.as_mut().unwrap();
        stats.sent.udp_age = Some(0);
        stats.received.udp_age = Some(0);
        assert!(get(&live).contains(tr("не обнаружен", "no voice")));
        live.traffic.as_mut().unwrap().sent.voice_age = Some(2);
        assert!(get(&live).contains(tr("отправку", "Outgoing")));
        live.traffic.as_mut().unwrap().received.voice_age = Some(3);
        assert!(get(&live).contains(tr("обе стороны", "both directions")));
        live.traffic.as_mut().unwrap().sent.voice_age = Some(21);
        assert!(get(&live).contains(tr("входящий", "Incoming")));
        live.discord_open = false;
        assert!(!get(&live).contains(tr("входящий", "Incoming")));
    }

    #[test]
    fn configuration_alone_does_not_confirm_routing() {
        let p = appearance::LIGHT;
        let mut live = Live {
            running: true,
            discord_open: true,
            system: SystemProxy::Same,
            traffic: Some(Traffic::default()),
            ..Live::default()
        };
        assert_ne!(live_rows(&live, p)[0].color, p.green);
        let stats = live.traffic.as_mut().unwrap();
        stats.sent.tcp_bytes = 10;
        stats.sent.tcp_age = Some(0);
        assert_ne!(live_rows(&live, p)[0].color, p.green);
        live.traffic.as_mut().unwrap().received.tcp_bytes = 12;
        live.traffic.as_mut().unwrap().received.tcp_age = Some(1);
        assert_eq!(live_rows(&live, p)[0].color, p.green);
        live.sockets.to_other_system_proxy = 1;
        assert_eq!(live_rows(&live, p)[0].color, p.amber);
    }
}

#[cfg(test)]
mod screenshots {
    use super::*;
    use crate::{Panel, SIZE as MAIN_SIZE, raster::Canvas};
    use drover_next::locale::Language;

    fn capture(name: &str, size: [f32; 2], mut draw: impl FnMut(&Context) -> bool) {
        let ctx = Context::default();
        appearance::set_fonts(&ctx);
        let mut canvas = Canvas::default();
        let [w, h] = size.map(|x| x as usize);
        let start = Instant::now();
        let mut complete = 0;
        while complete < 3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                if draw(ctx) {
                    complete += 1;
                }
            });
            canvas.render(
                &ctx,
                output.shapes,
                output.textures_delta,
                output.pixels_per_point,
                w,
                h,
            );
            assert!(start.elapsed() < Duration::from_secs(60));
            if complete == 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let bytes: Vec<u8> = canvas
            .pixels
            .iter()
            .flat_map(|pixel| {
                let [b, g, r, _] = pixel.to_le_bytes();
                [r, g, b]
            })
            .collect();
        let dir = if name.starts_with("log-") || name.starts_with("removal-") {
            "target"
        } else {
            "assets/screenshots"
        };
        std::fs::create_dir_all(dir).unwrap();
        image::save_buffer(
            format!("{dir}/{name}.png"),
            &bytes,
            w as u32,
            h as u32,
            image::ColorType::Rgb8,
        )
        .unwrap();
    }

    #[test]
    #[ignore = "Exports the real panel and diagnostics using a local unauthenticated proxy. Runs network checks."]
    fn export_readme_screenshots() {
        let mut panel = Panel::new();
        let proxy = panel.form.proxy().unwrap();
        assert!(proxy.credentials.is_none() && proxy.endpoint.ip().is_loopback());
        assert!(panel.snapshot.proxy.as_ref() == Some(&proxy) && panel.feedback.is_none());
        // Do not publish a custom folder or Windows user name in screenshots.
        assert_eq!(
            panel.detection.as_ref().unwrap().root(),
            Some(drover_next::discord::default_root().unwrap().as_path())
        );
        // Show the same live test run in both languages.
        let mut diag = DiagnosticWindow::new(proxy.clone());
        for (lang, code) in [(Language::Russian, "ru"), (Language::English, "en")] {
            lang.activate();
            panel.language = lang;
            panel.page = crate::Page::Main;
            panel.theme_override = Some(true);
            // The quick-start illustration shows a first launch. Do not
            // interrupt an existing connection to obtain the Enable button.
            let active = std::mem::replace(
                &mut panel.snapshot,
                crate::Snapshot {
                    status: crate::ServiceStatus::Missing,
                    ..Default::default()
                },
            );
            let clients = std::mem::take(&mut panel.detection.as_mut().unwrap().clients);
            panel.updated = Instant::now();
            capture(&format!("main-{code}"), MAIN_SIZE, |ctx| {
                panel.draw(ctx);
                true
            });
            panel.snapshot = active;
            panel.detection.as_mut().unwrap().clients = clients;
            panel.page = crate::Page::Settings;
            panel.theme_override = Some(false);
            capture(&format!("settings-{code}"), MAIN_SIZE, |ctx| {
                panel.draw(ctx);
                true
            });
            panel.navigate(crate::Page::Log);
            capture(&format!("log-{code}"), MAIN_SIZE, |ctx| {
                panel.draw(ctx);
                true
            });
            panel.navigate(crate::Page::Removal);
            capture(&format!("removal-{code}"), MAIN_SIZE, |ctx| {
                panel.draw(ctx);
                true
            });
            diag.style = None;
            capture(&format!("diagnostics-{code}"), SIZE, |ctx| {
                diag.draw(ctx, appearance::DARK, &mut panel.journal);
                diag.live.is_some() && diag.states.iter().all(|s| !matches!(s, State::Pending))
            });
        }
    }
}
