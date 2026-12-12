# Подготовка релиза

1. Проверь версию в `Cargo.toml`, актуальность лицензий и сборку для Windows x64. Панель собирается с Rust 1.100+, Windows SDK и компилятором ресурсов. Для нативной сборки MinGW используется LLD из комплекта Rust, если он установлен. Эти инструменты нужны только при сборке.
2. Собери артефакты следующими командами:

   ```powershell
   cargo fmt --all -- --check
   cargo clippy --locked --all-targets -- -D warnings
   cargo test --locked
   cargo build --locked --release --bin drover-next-ui
   python scripts/package-release.py
   ```

   Для локальной сборки MSVC установи `RUSTFLAGS=-C target-feature=+crt-static`, как в GitHub Actions. Упаковщик проверяет архитектуру EXE, наличие ресурсов и отсутствие импортов внешнего C/C++ runtime. Первичной сборкой для пользователей остаётся обычное окно Drover Next.

3. Проверь пакет в чистой Windows 11 x64. Запусти только EXE, нажми **Включить** и подтверди UAC. На первом запуске нужен интернет. После завершения установки проверь состояние службы и драйвера через `scripts/verify-host.ps1 -VerifyDownload`. Убедись, что повторное включение не переустанавливает ProxiFyre, затем проверь **Диагностику** с действующим SOCKS5-прокси. Если Windows запросит перезагрузку для драйвера, запусти EXE снова после неё.
4. Опубликуй исходники из `Drover-Next-v*-source.zip` в GitHub. Присутствующий GitHub Actions workflow проверяет исходники и собирает артефакты. На странице Releases прикрепи файлы `Drover-Next-v*-windows-x64.exe`, `Drover-Next-v*-windows-x64.zip` и `Drover-Next-v*-SHA256SUMS.txt`. Сборка не публикует релиз автоматически.

Исходник логотипа лежит в `assets/branding/drover-next.svg`. Готовые PNG и ICO хранятся в исходниках. Для перерисовки запусти `python scripts/render-icon.py --resvg <путь к resvg>`.

Для обновления списка лицензий используй `cargo about generate --locked --fail --output-file THIRD_PARTY_LICENSES.html assets/windows/licenses.hbs`. В EXE встраиваются иконка, версия и уведомления о лицензиях. Программа распространяется без подписи издателя. Подпись Microsoft относится к драйверу из отдельного пакета ProxiFyre.

## Проверка работающего приложения

Сетевые тесты запускай отдельно. При включённом INCY на локальном порту 10808 можно выполнить

```powershell
cargo test --release --locked --lib live_relay_through_incy -- --ignored --nocapture
cargo test --release --locked --test diagnostics -- --ignored live_discord_checks_through_incy live_http_discord_through_incy --nocapture
cargo test --release --locked --test installed -- --ignored read_live_status transparent_forwarding --test-threads=1 --nocapture
```

Последняя команда рассчитана на уже включённое правило 0.2.x или 0.3.0 в стандартной папке Discord. Временный клиент создаётся в отдельной подпапке Discord, запрашивает публичный Discord API и для SOCKS5 проверяет STUN. Затем тест удаляет свою копию. При наличии посторонней активности счётчики могут включать обмен самого Discord. Локальные тесты специально не должны записываться в счётчик голоса.

Для сервера с заведомо работающим IPv6 запусти отдельно `cargo test --release --locked --test diagnostics live_ipv6_through_incy -- --ignored --nocapture`. Отсутствие IPv6 у внешнего сервера не является ошибкой самой сборки.

На отдельной тестовой машине проверь включение, сохранение при выключенном состоянии, переключение между HTTP и SOCKS5, восстановление после ошибки запуска, перезагрузку и удаление. Повтори при наличии чужого правила. Удаление ProxiFyre при этом должно быть недоступно.


## Скриншоты для README

При включённом локальном прокси без пароля запусти `cargo test --release --locked --bin drover-next-ui export_readme_screenshots -- --ignored`. Тест выполняет сетевые проверки и сохраняет окна из буфера отрисовки приложения в `assets/screenshots`. Для иллюстрации быстрого старта главное окно показывает первый запуск до включения прокси. Фактическое состояние служб не меняется. Диагностика использует один набор результатов для обоих языков. Перед публикацией проверь снимки и подписи в обеих версиях README. Настройки языка на компьютере при этом не меняются.
