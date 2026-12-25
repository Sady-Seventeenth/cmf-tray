# CMF Tray v2.0 (Rust Edition)

[🇷🇺 Описание на русском](#-описание-на-русском) | [🇬🇧 English Description](#-english-description)

---

## 🇷🇺 Описание на русском

Сверхлёгкая нативная утилита для системного трея Windows для управления наушниками **CMF by Nothing / Nothing** (CMF Buds, Buds Pro, Buds Pro 2, Nothing Ear и др.) без мобильного приложения.

Версия **2.0** полностью переписана с C# (.NET 8 + WPF + WinForms) на чистый **Rust + Win32 API + Direct2D + DirectWrite + WinHTTP** без сторонних рантаймов и фреймворков.

| Параметр | v1.1 (C# / .NET 8) | v2.0 (Rust / Win32 + D2D) |
|---|---:|---:|
| Размер `CmfTray.exe` | ~68,5 МБ | **~355 КБ** |
| ОЗУ в простое (Private) | ~71–107 МБ | **~2,2 МБ** |
| ОЗУ в простое (Working Set) | ~111 МБ | **~4,8 МБ** |
| Нагрузка на CPU в простое | 0% | **0%** |

### ✨ Возможности

- **Пиксельная графика и иконка в стиле Nothing**:
  - Иконка в трее — улыбающийся пиксельный кот (`24×24`) в больших полноразмерных наушниках в стиле **Nothing Headphone (1)** (активное и спящее отключённое состояния, чёткие контуры для светлой и тёмной панели задач).
  - Спрайты кота за ноутбуком и со смартфоном для переключателя источника звука.
- **Компактная LMB-панель (`344 × 288 DIP`)**:
  - Раздельный заряд **L / R / Кейс** с табличными цифрами (`tnum`), векторной молнией зарядки и предупреждением при `≤ 20%`.
  - **Переключение звука (Dual Connection)**: мгновенно глушит/возвращает звук ПК, чтобы наушники сразу перешли на телефон и обратно.
  - **Управление шумом**: Шумоподавление / Прозрачность / Выкл.
  - **Ультра бас**: тумблер + 5-ступенчатый слайдер с числовой индикацией.
  - **Низкая задержка**: удобный тумблер прямо внизу основной панели.
  - Поддержка клавиатуры (`Tab` / `Shift+Tab`, `←`/`→`, `Enter`/`Space`, `Esc`) и hover-подсветки.
- **Адаптивная тема под обои с контрастом WCAG 2.2 AA**:
  - Сжимает обои до `48×48` через WIC (с кэшированием по пути и mtime), подбирает акцент и автоматически проверяет контраст текста кнопок `≥ 4.5:1`.
- **Чистое служебное ПКМ-меню (`236 × 224 DIP`)**:
  - Статус подключения, `Открыть панель`, `Переподключить`, `Выбрать устройство…`, **`Проверить обновления`**, `Автозапуск с Windows`, `Выход`.
- **Автообновление в 1 клик**:
  - Ручная проверка последнего релиза на GitHub через нативный `WinHTTP` (HTTPS, проверка доверенных доменов GitHub), безопасная подмена `.exe` и чистый перезапуск.
- **Тёмный Direct2D-диалог выбора устройства** с поддержкой Per-Monitor DPI (корректная работа на связке 2.5K + FullHD мониторов).
- **Минимальное потребление ОЗУ**:
  - Программный Direct2D/WARP-рендерер и DIB-буферы создаются лениво только на время открытия окна, освобождаются при скрытии и сбрасываются через `SetProcessWorkingSetSizeEx`.
- **Умное автоподключение** без зашитых MAC-адресов и серийных номеров (работает на любом ПК из коробки).

---

### 🚀 Скачать и запустить

1. Перейдите в **[Releases](../../releases)** и скачайте `CmfTray.exe` (около 355 КБ).
2. Запустите файл (при первом запуске Windows SmartScreen может показать предупреждение — нажмите *«Подробнее»* → *«Выполнить в любом случае»*).
3. Управление:
   - **ЛКМ по иконке** — открыть панель управления наушниками.
   - **ПКМ по иконке** — служебное меню (включая проверку обновлений и автозапуск).

---

### 🛠️ Сборка из исходников

Требуется **Rust** (stable, `x86_64-pc-windows-msvc`) и Build Tools для Visual Studio (C++):

```bash
# Запуск модульных тестов
cargo test

# Сборка компактного release-бинарника (LTO + strip + opt-level="s")
cargo build --release
```

Готовый файл появится в `target/release/CmfTray.exe`.

---

## 🇬🇧 English Description

An ultra-lightweight native Windows tray app to control **CMF / Nothing earbuds** — noise control, Ultra Bass, Low Latency gaming mode, L/R/Case battery, dual-connection audio switching, and 1-click GitHub self-updates — right from your taskbar.

Version **2.0** is a complete rewrite from C# (.NET 8) to pure **Rust + Win32 API + Direct2D + DirectWrite + WinHTTP** (~355 KB executable, ~2.2 MB idle private RAM).

> Unofficial. Not affiliated with, or endorsed by, Nothing. Protocol reverse-engineered by the community (`radiance-project/ear-web`, `bharadwaj-raju`).

### Highlights

- **Native Rust Performance**: Zero runtime dependencies, ~355 KB single binary, ~2.2 MB idle private RAM, lazy D2D/WARP teardown + `SetProcessWorkingSetSizeEx` trimming on hide, 0% idle CPU.
- **Pixel-Art Cat Icons**: Native `24×24` happy pixel-art cat wearing Nothing Headphone (1)-style over-ear headphones in the system tray (sharp on both dark and light taskbars) plus laptop/phone cat sprites for audio switching.
- **Compact LMB Flyout (`344 × 288 DIP`)**: L/R/Case battery with tabular numerals and vector charging bolt, low-battery warning (`≤ 20%`), Dual Connection audio switch, ANC / Transparency / Off, Ultra Bass toggle + 5-step slider, and inline Low Latency toggle with full keyboard navigation.
- **WCAG 2.2 AA Wallpaper Theme**: Downscales wallpaper to `48×48` via WIC (cached by path + mtime) and enforces `≥ 4.5:1` contrast ratio on accent buttons.
- **Clean Utility RMB Menu (`236 × 224 DIP`)**: Status, Open Panel, Reconnect, Choose Device (custom dark Direct2D + Acrylic picker), **Check for Updates** (1-click WinHTTP GitHub Releases self-updater), Start with Windows, and Quit.
- **Multi-Monitor DPI Safe**: PerMonitorV2 positioning above the taskbar on the active display.

### Build from Source

Requires **Rust** (`stable-x86_64-pc-windows-msvc`) and MSVC build tools:

```bash
cargo test
cargo build --release
```

### License

MIT — see [LICENSE](LICENSE).
