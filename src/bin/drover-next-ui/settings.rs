use super::{
    Action, ButtonTone, Icon, Language, Paint, Panel, appearance, choice, journal, label, relative,
    toggle, tr,
};
use egui::{Color32, Rect, RichText, Ui, vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Main,
    Settings,
    Log,
    Removal,
}

impl Panel {
    pub(super) fn navigate(&mut self, page: Page) {
        self.page = page;
        self.notice = None;
        self.remove_engine = false;
        self.confirm_remove = false;
        self.report = if page == Page::Log {
            self.journal.report()
        } else {
            String::new()
        };
    }

    pub(super) fn management(&mut self, ui: &mut Ui, w: Rect, p: Paint) {
        let enabled = self.job.is_none();
        let back = relative(w, 21., 85., 38., 38.);
        let name = match self.page {
            Page::Settings => tr("Настройки", "Settings"),
            Page::Log => tr("Журнал", "Log"),
            Page::Removal => tr("Удаление", "Uninstall"),
            Page::Main => return,
        };
        if appearance::icon_button(
            ui,
            back,
            Icon::Back,
            tr("Назад", "Back"),
            p.icon,
            p.separator,
        )
        .clicked()
            && enabled
        {
            self.navigate(if self.page == Page::Settings {
                Page::Main
            } else {
                Page::Settings
            });
            ui.ctx().request_repaint();
            return;
        }
        label(
            ui,
            relative(w, 65., 84., 360., 40.),
            name,
            22.,
            true,
            p.text,
        );
        match self.page {
            Page::Settings => self.options(ui, w, p),
            Page::Log => self.log_page(ui, w, p),
            Page::Removal => self.removal(ui, w, p),
            Page::Main => {}
        }
        let message = if !enabled {
            Some((self.pending, false))
        } else {
            self.notice
        };
        if let Some((note, error)) = message {
            label(
                ui,
                relative(w, 23., 566., w.width() - 46., 30.),
                note,
                13.4,
                false,
                if error { p.error } else { p.green },
            )
            .on_hover_text(note);
        }
    }

    fn options(&mut self, ui: &mut Ui, w: Rect, p: Paint) {
        let width = w.width() - 44.;
        let prefs = relative(w, 22., 136., width, 152.);
        card(ui, prefs, p);
        let lang = relative(prefs, 18., 19., width - 36., 46.);
        section(ui, lang, Icon::Globe, tr("Язык", "Language"), p.blue, p);
        let theme = relative(prefs, 18., 87., width - 36., 46.);
        section(
            ui,
            theme,
            if p.dark { Icon::Moon } else { Icon::Sun },
            tr("Тема", "Theme"),
            p.blue,
            p,
        );
        ui.painter().hline(
            prefs.left() + 18. ..=prefs.right() - 18.,
            prefs.top() + 76.,
            egui::Stroke::new(1_f32, p.edge),
        );
        let language = selector(
            ui,
            lang,
            [tr("Системный", "System"), "Русский", "English"],
            self.language as usize,
            p,
        );
        if let Some(index) = language {
            let next = [Language::System, Language::Russian, Language::English][index];
            if next.save().is_ok() {
                self.language = next;
                self.feedback = None;
                self.notice = None;
            } else {
                self.notice = Some((
                    tr(
                        "Не удалось сохранить язык",
                        "Could not save your language preference",
                    ),
                    true,
                ));
            }
            ui.ctx().request_repaint();
        }
        let current = match self.theme_override {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        };
        if let Some(i) = selector(
            ui,
            theme,
            [
                tr("Системная", "System"),
                tr("Светлая", "Light"),
                tr("Тёмная", "Dark"),
            ],
            current,
            p,
        ) {
            self.theme_override = [None, Some(true), Some(false)][i];
            ui.ctx().request_repaint();
        }

        let client = relative(w, 22., 300., width, 93.);
        card(ui, client, p);
        section(
            ui,
            relative(client, 18., 9., width - 36., 40.),
            Icon::Layers,
            "Discord",
            p.blue,
            p,
        );
        let selection = self
            .detection
            .as_ref()
            .ok()
            .and_then(|d| d.selected.as_ref());
        let manual = selection.is_some_and(|s| s.manual);
        let text = match selection {
            Some(s)
                if super::discord::default_root()
                    .as_deref()
                    .is_ok_and(|r| r == s.root) =>
            {
                r"%LOCALAPPDATA%\Discord".to_string()
            }
            Some(s) => s.root.display().to_string(),
            None if self.detection.as_ref().is_ok_and(|d| d.multiple) => tr(
                "Несколько установок. Выбери Discord.exe.",
                "Multiple installations. Select Discord.exe.",
            )
            .into(),
            None => tr(
                "Запусти Discord или выбери Discord.exe.",
                "Open Discord or select Discord.exe.",
            )
            .into(),
        };
        label(
            ui,
            relative(client, 20., 53., width - 40., 28.),
            &text,
            13.2,
            false,
            if selection.is_some() {
                p.muted
            } else {
                p.amber
            },
        )
        .on_hover_text(&text);
        if appearance::action(
            ui,
            relative(client, width - 253., 11., 101., 36.),
            tr("Авто", "Auto"),
            Icon::Bolt,
            if manual {
                ButtonTone::Normal
            } else {
                ButtonTone::Auto
            },
            true,
            p,
        )
        .on_hover_text(tr(
            "Искать по процессам и настройкам Windows",
            "Detect from running apps and Windows settings",
        ))
        .clicked()
        {
            self.preferred = None;
            self.refresh();
            self.notice = Some((
                tr(
                    "Автопоиск выполнен. Проверь выбор перед включением.",
                    "Scan complete. Check the selection before enabling.",
                ),
                false,
            ));
        }
        if appearance::action(
            ui,
            relative(client, width - 143., 11., 125., 36.),
            tr("Выбрать", "Browse"),
            Icon::Document,
            ButtonTone::Normal,
            true,
            p,
        )
        .on_hover_text(tr(
            "Указать подписанный Discord.exe",
            "Choose a signed Discord.exe",
        ))
        .clicked()
        {
            match select_client() {
                Ok(Some(choice)) => {
                    self.preferred = Some(choice);
                    self.refresh();
                    self.notice = Some((
                        tr(
                            "Вернись на главный экран и примени настройки.",
                            "Return to the main window and apply the settings.",
                        ),
                        false,
                    ));
                }
                Ok(None) => {}
                Err(_) => {
                    self.notice = Some((
                        tr(
                            "Выбери официальный Discord.exe на локальном диске.",
                            "Choose the official Discord.exe on a local drive.",
                        ),
                        true,
                    ))
                }
            }
        }
        let log = relative(w, 22., 405., width, 78.);
        card(ui, log, p);
        section(
            ui,
            relative(log, 18., 5., width - 36., 40.),
            Icon::Document,
            tr("Журнал", "Log"),
            p.green,
            p,
        );
        label(
            ui,
            relative(log, 21., 45., width - 44., 22.),
            tr(
                "Обезличенные события сеанса. Копирование и экспорт в TXT.",
                "Anonymous session events. Copy or save as TXT.",
            ),
            13.,
            false,
            p.muted,
        );
        if appearance::action(
            ui,
            relative(log, width - 143., 9., 125., 35.),
            tr("Открыть", "Open"),
            Icon::Document,
            ButtonTone::Auto,
            true,
            p,
        )
        .clicked()
        {
            self.navigate(Page::Log);
        }
        let remove = relative(w, 22., 495., width, 63.);
        card(ui, remove, p);
        section(
            ui,
            relative(remove, 18., 11., width - 36., 40.),
            Icon::Trash,
            tr("Удаление", "Uninstall"),
            p.error,
            p,
        );
        if appearance::action(
            ui,
            relative(remove, width - 143., 14., 125., 35.),
            tr("Выбрать", "Options"),
            Icon::Layers,
            ButtonTone::Normal,
            true,
            p,
        )
        .clicked()
        {
            self.navigate(Page::Removal);
        }
        if self.notice.is_none() {
            label(
                ui,
                relative(w, 24., 566., width, 29.),
                tr(
                    "Тема действует до закрытия окна.",
                    "Theme changes last until the window closes.",
                ),
                12.8,
                false,
                p.muted,
            );
        }
    }

    fn log_page(&mut self, ui: &mut Ui, w: Rect, p: Paint) {
        let width = w.width() - 44.;
        let area = relative(w, 22., 136., width, 362.);
        card(ui, area, p);
        label(
            ui,
            relative(area, 18., 12., width - 36., 25.),
            tr("Снимок текущего сеанса", "Session snapshot"),
            16.,
            true,
            p.text,
        );
        label(
            ui,
            relative(area, 18., 41., width - 36., 22.),
            tr(
                "Без адресов, логинов и паролей. Отправки в сеть нет.",
                "No addresses, usernames or passwords. Nothing is uploaded.",
            ),
            13.3,
            false,
            p.muted,
        );
        let inner = relative(area, 14., 76., width - 28., 271.);
        ui.painter().rect_filled(inner, 10, p.field);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner.shrink(11.)));
        egui::ScrollArea::vertical()
            .id_salt("support-log")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(&mut child, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&self.report)
                            .monospace()
                            .size(12.2)
                            .color(p.text),
                    )
                    .selectable(true)
                    .wrap(),
                );
            });
        if appearance::action(
            ui,
            relative(w, w.width() - 180., 85., 158., 36.),
            tr("Обновить", "Refresh"),
            Icon::Bolt,
            ButtonTone::Normal,
            true,
            p,
        )
        .clicked()
        {
            self.report = self.journal.report();
            self.notice = None;
        }
        let half = (width - 12.) / 2.;
        if appearance::action(
            ui,
            relative(w, 22., 514., half, 43.),
            tr("Скопировать", "Copy"),
            Icon::Copy,
            ButtonTone::Normal,
            true,
            p,
        )
        .clicked()
        {
            ui.ctx().copy_text(self.report.clone());
            self.notice = Some((tr("Журнал скопирован.", "Log copied."), false));
        }
        if appearance::action(
            ui,
            relative(w, 34. + half, 514., half, 43.),
            tr("Сохранить TXT", "Save TXT"),
            Icon::Save,
            ButtonTone::Primary,
            true,
            p,
        )
        .clicked()
        {
            self.notice = match journal::save(&self.report) {
                Ok(true) => Some((tr("Журнал сохранён.", "Log saved."), false)),
                Ok(false) => None,
                Err(_) => Some((
                    tr(
                        "Не удалось сохранить файл. Выбери доступную папку и формат TXT.",
                        "Could not save. Choose a writable folder and a .txt file.",
                    ),
                    true,
                )),
            };
        }
        if self.notice.is_none() {
            label(
                ui,
                relative(w, 23., 565., width, 31.),
                tr(
                    "После закрытия окна журнал очистится.",
                    "The log is cleared when you close the panel.",
                ),
                13.,
                false,
                p.muted,
            );
        }
    }

    fn removal(&mut self, ui: &mut Ui, w: Rect, p: Paint) {
        let busy = self.job.is_some();
        let width = w.width() - 44.;
        let area = relative(w, 22., 136., width, 226.);
        card(ui, area, p);
        section(
            ui,
            relative(area, 18., 14., width - 36., 42.),
            Icon::Trash,
            "Drover Next",
            p.error,
            p,
        );
        label(
            ui,
            relative(area, 22., 66., width - 44., 24.),
            tr(
                "Удалятся служба, настройки и правило для Discord.",
                "This removes the service, settings and Discord rule.",
            ),
            14.,
            false,
            p.text,
        );
        label(
            ui,
            relative(area, 22., 93., width - 44., 24.),
            tr(
                "Скачанный EXE можно удалить после закрытия окна.",
                "Close the window before deleting the downloaded EXE.",
            ),
            13.5,
            false,
            p.muted,
        );
        let engine_allowed = self.snapshot.rule && !self.snapshot.shared;
        if !engine_allowed {
            self.remove_engine = false;
        }
        toggle(
            ui,
            relative(area, 22., 133., width - 44., 35.),
            tr("Также удалить ProxiFyre", "Also uninstall ProxiFyre"),
            &mut self.remove_engine,
            engine_allowed && !busy && !self.confirm_remove,
            p,
        );
        let explanation = if self.snapshot.shared {
            tr(
                "В ProxiFyre есть другие правила. Они сохранятся.",
                "Other ProxiFyre rules will stay in place.",
            )
        } else {
            tr(
                "Общий сетевой драйвер и Visual C++ останутся.",
                "The shared network driver and Visual C++ will stay installed.",
            )
        };
        label(
            ui,
            relative(area, 22., 174., width - 44., 24.),
            explanation,
            13.,
            false,
            p.muted,
        );
        let apps = relative(w, 22., 377., width, 72.);
        card(ui, apps, p);
        label(
            ui,
            relative(apps, 20., 14., 248., 42.),
            tr("Компоненты Windows", "Windows components"),
            14.7,
            true,
            p.text,
        );
        if appearance::action(
            ui,
            relative(apps, width - 260., 16., 240., 40.),
            tr("Приложения Windows", "Windows apps"),
            Icon::Layers,
            ButtonTone::Normal,
            !busy,
            p,
        )
        .on_hover_text(tr(
            "Здесь можно удалить Windows Packet Filter, если он больше нигде не нужен.",
            "Remove Windows Packet Filter here only if no other app needs it.",
        ))
        .clicked()
        {
            super::open_apps();
        }
        let installed = self.snapshot.rule || self.snapshot.installed;
        let note = if !installed {
            tr(
                "Нет установленных компонентов Drover.",
                "No Drover components installed.",
            )
        } else if self.confirm_remove {
            tr(
                "Подтверди удаление. Проксирование Discord остановится.",
                "Confirm removal. Discord proxying will stop.",
            )
        } else {
            tr(
                "Для удаления потребуется подтверждение Windows.",
                "Windows will ask for permission to uninstall.",
            )
        };
        label(
            ui,
            relative(w, 24., 461., width, 30.),
            note,
            13.7,
            false,
            if self.confirm_remove {
                p.error
            } else {
                p.muted
            },
        );
        if appearance::action(
            ui,
            relative(w, 22., 504., 161., 44.),
            tr("Отмена", "Cancel"),
            Icon::Back,
            ButtonTone::Normal,
            !busy,
            p,
        )
        .clicked()
        {
            self.navigate(Page::Settings);
            return;
        }
        if appearance::action(
            ui,
            relative(w, w.width() - 253., 504., 231., 44.),
            if self.confirm_remove {
                tr("Да, удалить", "Yes, uninstall")
            } else {
                tr("Удалить Drover", "Uninstall Drover")
            },
            Icon::Trash,
            ButtonTone::Normal,
            !busy && installed,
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
        if !busy && let Some((error, true)) = &self.feedback {
            label(
                ui,
                relative(w, 22., 568., width, 26.),
                error,
                13.,
                false,
                p.error,
            )
            .on_hover_text(error);
        }
    }
}

fn select_client() -> anyhow::Result<Option<super::Selection>> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
        OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_NODEREFERENCELINKS, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows_sys::core::w;
    let mut buffer = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: w!("Discord.exe\0Discord.exe\0"),
        nFilterIndex: 1,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_NODEREFERENCELINKS
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        anyhow::ensure!(unsafe { CommDlgExtendedError() } == 0, "File dialog failed");
        return Ok(None);
    }
    let len = buffer.iter().position(|v| *v == 0).unwrap_or(buffer.len());
    let path = String::from_utf16(&buffer[..len])?;
    super::discord::manual(std::path::Path::new(&path)).map(Some)
}

fn section(ui: &mut Ui, row: Rect, icon: Icon, title: &str, color: Color32, p: Paint) {
    let center = row.left_center() + vec2(19., 0.);
    ui.painter().rect_filled(
        Rect::from_center_size(center, vec2(36., 36.)),
        10,
        color.gamma_multiply(0.13),
    );
    appearance::icon(ui.painter(), center, 21., icon, color);
    label(
        ui,
        relative(row, 49., 0., 148., row.height()),
        title,
        16.,
        true,
        p.text,
    );
}

fn card(ui: &Ui, area: Rect, p: Paint) {
    appearance::surface(ui.painter(), area, 16, p.panel, p.edge);
}

fn selector(ui: &mut Ui, row: Rect, titles: [&str; 3], current: usize, p: Paint) -> Option<usize> {
    let track = relative(row, row.width() - 356., 3., 356., 40.);
    ui.painter().rect_filled(track, 11, p.field);
    ui.painter().rect_stroke(
        track,
        11,
        egui::Stroke::new(1_f32, p.edge),
        egui::StrokeKind::Inside,
    );
    let part = (track.width() - 6.) / 3.;
    let mut clicked = None;
    for (i, title) in titles.into_iter().enumerate() {
        let rect = relative(track, 3. + i as f32 * part, 3., part, 34.);
        if choice(ui, rect, title, current == i, true, p) && current != i {
            clicked = Some(i);
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Form, SIZE};
    use drover_next::proxy::{Credentials, Proxy};
    use egui::{Context, Event, Modifiers, PointerButton, RawInput};

    #[test]
    fn settings_can_preview_and_copy_without_leaking_the_form() {
        let ctx = Context::default();
        appearance::set_fonts(&ctx);
        let mut panel = Panel::new();
        let mut proxy = Proxy::socks("192.0.2.21:54321".parse().unwrap());
        proxy.credentials = Some(Credentials {
            user: "private-account".into(),
            password: "not-for-the-log".into(),
        });
        panel.form = Form::from(proxy);
        panel.feedback = Some((r"C:\Users\Private\settings".into(), true));
        let frame = |p: &mut Panel, events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE.into())),
                    events,
                    ..Default::default()
                },
                |ctx| p.draw(ctx),
            )
        };
        let click = |panel: &mut Panel, x, y| {
            let pos = egui::pos2(x, y);
            frame(panel, vec![]);
            frame(panel, vec![Event::PointerMoved(pos)]);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(panel, vec![button(true)]);
            frame(panel, vec![button(false)])
        };
        click(&mut panel, 342., 34.);
        assert!(panel.page == Page::Settings);
        click(&mut panel, 482., 433.);
        assert!(panel.page == Page::Log);
        let output = click(&mut panel, 144., 535.);
        let text = output
            .platform_output
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                egui::OutputCommand::CopyText(value) => Some(value),
                _ => None,
            })
            .expect("copy action should emit a plain text report");
        assert_eq!(text, &panel.report);
        for secret in [
            "192.0.2.21",
            "54321",
            "private-account",
            "not-for-the-log",
            "Private",
            "Users",
        ] {
            assert!(!text.contains(secret));
        }
        click(&mut panel, 40., 105.);
        assert!(panel.page == Page::Settings);
        click(&mut panel, 480., 524.);
        assert!(panel.page == Page::Removal && !panel.confirm_remove && panel.job.is_none());
        click(&mut panel, 84., 526.);
        assert!(panel.page == Page::Settings && panel.job.is_none());
    }
}
