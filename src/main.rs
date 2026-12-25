#![cfg_attr(not(test), windows_subsystem = "windows")]

mod audio;
mod bluetooth;
mod flyout;
mod icons;
mod menu;
mod picker;
mod protocol;
mod sprites;
mod theme;
mod tray;
mod updater;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, GWLP_USERDATA, KillTimer, MSG, PostQuitMessage, RegisterClassW,
    SetTimer, SetWindowLongPtrW, TranslateMessage, WM_APP, WM_LBUTTONUP, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSW,
};
use windows_core::w;

use bluetooth::{BtEvent, Candidate, RfcommClient};
use flyout::{
    ACTION_ANC_HIGH, ACTION_ANC_OFF, ACTION_ANC_TRANS, ACTION_AUDIO_SWITCH,
    ACTION_BASS_LEVEL_BASE, ACTION_BASS_TOGGLE, ACTION_FLYOUT_SHOWN, ACTION_LATENCY_TOGGLE,
    ACTION_RECONNECT, FlyoutWindow,
};
use icons::TrayIcons;
use menu::{ContextMenu, ContextMenuState};
use protocol::{AncMode, BatteryState, MAX_BASS_LEVEL};
use theme::ThemeCache;
use tray::{
    CMD_AUTOSTART, CMD_CHECK_UPDATES, CMD_CHOOSE_DEVICE, CMD_OPEN_PANEL, CMD_QUIT, CMD_RECONNECT,
    TrayIcon,
};
use updater::UpdateEvent;

// Custom window messages
const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_BT_EVENT: u32 = WM_APP + 2;
const WM_APP_FLYOUT_ACTION: u32 = WM_APP + 3;
const WM_APP_MENU_ACTION: u32 = WM_APP + 4;
const WM_APP_UPDATE_EVENT: u32 = WM_APP + 5;

// Win32 Timer IDs
const TIMER_BATTERY: usize = 1; // 5 minutes
const TIMER_STATE: usize = 2; // 4 seconds
const TIMER_RECONNECT: usize = 3; // 6 seconds
const TIMER_DELAYED_ANC: usize = 4; // 300 ms one-shot
const TIMER_DELAYED_LATENCY: usize = 5; // 300 ms one-shot

struct App {
    hwnd: HWND,
    icons: TrayIcons,
    tray: TrayIcon,
    flyout: Box<FlyoutWindow>,
    context_menu: Box<ContextMenu>,
    client: Arc<RfcommClient>,
    events: Arc<Mutex<VecDeque<BtEvent>>>,
    theme_cache: ThemeCache,
    connecting: Arc<AtomicBool>,
    updating: Arc<AtomicBool>,
    update_events: Arc<Mutex<VecDeque<UpdateEvent>>>,
    mutex: Option<HANDLE>,

    device: Option<Candidate>,
    battery: BatteryState,
    anc: Option<AncMode>,
    bass_on: bool,
    bass_level: u8,
    low_lag: Option<bool>,
    phone_audio: bool,
    warned_low_battery: bool,
}

impl App {
    fn refresh_state(&mut self) {
        if !self.client.is_connected() {
            return;
        }
        self.try_send(&protocol::read_battery());
        self.try_send(&protocol::read_anc());
        self.try_send(&protocol::read_enhanced_bass());
        self.try_send(&protocol::read_latency());
        self.phone_audio = audio::is_muted();
        self.flyout.state_mut().phone_audio = self.phone_audio;
        self.flyout.redraw();
    }

    fn toggle_audio_channel(&mut self) {
        self.phone_audio = !self.phone_audio;
        audio::set_mute(self.phone_audio);
        self.flyout.state_mut().phone_audio = self.phone_audio;
        self.flyout.redraw();

        if self.phone_audio {
            self.tray.notify(
                "CMF Buds",
                "Звук ноутбука заглушен. Наушники передают звук с телефона.",
                false,
            );
        } else {
            self.tray
                .notify("CMF Buds", "Звук возвращен на ноутбук.", false);
        }
    }

    fn set_anc(&mut self, mode: AncMode) {
        self.try_send(&protocol::set_anc(mode));
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_DELAYED_ANC, 300, None);
        }
    }

    fn set_low_lag(&mut self, on: bool) {
        self.low_lag = Some(on);
        self.flyout.state_mut().low_lag = Some(on);
        self.flyout.redraw();
        self.try_send(&protocol::set_latency(on));
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_DELAYED_LATENCY, 300, None);
        }
    }

    fn try_send(&mut self, frame: &[u8]) {
        if self.client.send(frame).is_err() {
            self.client.disconnect();
            self.on_disconnected();
        }
    }

    fn begin_auto_connect(&mut self) {
        if self.client.is_connected() || self.connecting.swap(true, Ordering::AcqRel) {
            return;
        }
        let client = Arc::clone(&self.client);
        let events = Arc::clone(&self.events);
        let connecting = Arc::clone(&self.connecting);
        let hwnd_raw = self.hwnd.0 as isize;

        thread::spawn(move || {
            let list = bluetooth::list_paired_earbuds();
            let target = list.into_iter().next();
            let res = match target {
                Some(c) if c.connected => client
                    .connect(c.address, hwnd_raw, WM_APP_BT_EVENT, Arc::clone(&events))
                    .map(|()| c),
                Some(c) => Err(format!("not_connected:{}", c.name)),
                None => Err("no_device".to_string()),
            };
            connecting.store(false, Ordering::Release);
            if let Ok(mut q) = events.lock() {
                q.push_back(BtEvent::ConnectResult(res));
            }
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    WM_APP_BT_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    }

    fn connect_selected(&mut self, candidate: Candidate) {
        if self.connecting.swap(true, Ordering::AcqRel) {
            return;
        }
        self.flyout.state_mut().status = "Подключение…".to_string();
        self.flyout.redraw();

        let client = Arc::clone(&self.client);
        let events = Arc::clone(&self.events);
        let connecting = Arc::clone(&self.connecting);
        let hwnd_raw = self.hwnd.0 as isize;

        thread::spawn(move || {
            let res = client
                .connect(
                    candidate.address,
                    hwnd_raw,
                    WM_APP_BT_EVENT,
                    Arc::clone(&events),
                )
                .map(|()| candidate);
            connecting.store(false, Ordering::Release);
            if let Ok(mut q) = events.lock() {
                q.push_back(BtEvent::ConnectResult(res));
            }
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    WM_APP_BT_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    }

    fn choose_device(&mut self) {
        let list = bluetooth::list_paired_earbuds();
        if list.is_empty() {
            self.tray.notify(
                "CMF Buds",
                "Сопряженные устройства не найдены. Подключите наушники в настройках Windows.",
                false,
            );
            return;
        }
        let theme = self.theme_cache.extract();
        if let Some(sel) = picker::pick_device(self.hwnd, &list, theme) {
            self.connect_selected(sel);
        }
    }

    fn drain_bt_events(&mut self) {
        let drained: Vec<BtEvent> = self
            .events
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();

        for ev in drained {
            match ev {
                BtEvent::Frame(frame) => self.on_frame(&frame),
                BtEvent::Disconnected => self.on_disconnected(),
                BtEvent::ConnectResult(Ok(c)) => {
                    self.device = Some(c.clone());
                    let tip = format!("CMF Tray — {}", c.name);
                    self.tray.update(self.icons.connected, &tip);
                    let st = self.flyout.state_mut();
                    st.connected = true;
                    st.device_name = c.name;
                    st.status = "Подключено".to_string();
                    self.flyout.redraw();
                    self.refresh_state();
                }
                BtEvent::ConnectResult(Err(err)) => {
                    if let Some(name) = err.strip_prefix("not_connected:") {
                        let st = self.flyout.state_mut();
                        st.connected = false;
                        st.device_name = name.to_string();
                        st.status = "Отключено".to_string();
                        self.flyout.redraw();
                    } else if !self.client.is_connected() {
                        self.on_disconnected();
                    }
                }
            }
        }
    }

    fn on_frame(&mut self, frame: &[u8]) {
        match protocol::get_command(frame) {
            protocol::RESP_BATTERY | protocol::PUSH_BATTERY => {
                let b = protocol::parse_battery(frame);
                self.battery = b;
                let tip = format!(
                    "CMF Tray — L{}% R{}% Кейс{}%",
                    b.left_pct.map_or("—".to_string(), |v| v.to_string()),
                    b.right_pct.map_or("—".to_string(), |v| v.to_string()),
                    b.case_pct.map_or("—".to_string(), |v| v.to_string()),
                );
                self.tray.update_tip(&tip);
                self.flyout.state_mut().battery = b;
                self.flyout.redraw();
                self.check_low_battery(b);
            }
            protocol::RESP_ANC | protocol::PUSH_ANC => {
                if let Some(mode) = protocol::parse_anc(frame) {
                    self.anc = Some(mode);
                    self.flyout.state_mut().anc = Some(mode);
                    self.flyout.redraw();
                }
            }
            protocol::RESP_ENHANCED_BASS => {
                if let Some((enabled, level)) = protocol::parse_enhanced_bass(frame) {
                    self.bass_on = enabled;
                    self.bass_level = level;
                    let st = self.flyout.state_mut();
                    st.bass_on = enabled;
                    st.bass_level = level;
                    self.flyout.redraw();
                }
            }
            protocol::RESP_LATENCY | protocol::RESP_LATENCY_ALT => {
                if let Some(on) = protocol::parse_latency(frame) {
                    self.low_lag = Some(on);
                    self.flyout.state_mut().low_lag = Some(on);
                    self.flyout.redraw();
                }
            }
            _ => {}
        }
    }

    fn on_disconnected(&mut self) {
        self.battery = BatteryState::default();
        self.anc = None;
        self.low_lag = None;
        self.tray
            .update(self.icons.disconnected, "CMF Tray — отключено");
        let name = self
            .device
            .as_ref()
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "CMF Buds".to_string());
        let st = self.flyout.state_mut();
        st.connected = false;
        st.device_name = name;
        st.status = "Отключено".to_string();
        st.battery = BatteryState::default();
        st.anc = None;
        st.low_lag = None;
        self.flyout.redraw();
    }

    fn check_low_battery(&mut self, b: BatteryState) {
        let left_low = b.left_pct.is_some_and(|v| v <= 20) && !b.left_charging;
        let right_low = b.right_pct.is_some_and(|v| v <= 20) && !b.right_charging;
        if left_low || right_low {
            if !self.warned_low_battery {
                self.warned_low_battery = true;
                let msg = format!(
                    "Низкий заряд батареи: L: {}%, R: {}%. Пора убрать наушники в кейс.",
                    b.left_pct.unwrap_or(0),
                    b.right_pct.unwrap_or(0)
                );
                self.tray.notify("CMF Buds", &msg, true);
            }
        } else if b.left_pct.unwrap_or(100) > 25 && b.right_pct.unwrap_or(100) > 25 {
            self.warned_low_battery = false;
        }
    }

    fn handle_flyout_action(&mut self, action: usize) {
        match action {
            ACTION_AUDIO_SWITCH => self.toggle_audio_channel(),
            ACTION_ANC_HIGH => self.set_anc(AncMode::AncHigh),
            ACTION_ANC_TRANS => self.set_anc(AncMode::Transparency),
            ACTION_ANC_OFF => self.set_anc(AncMode::Off),
            ACTION_BASS_TOGGLE => {
                self.bass_on = self.flyout.state_mut().bass_on;
                self.try_send(&protocol::set_enhanced_bass(self.bass_on, self.bass_level));
            }
            ACTION_RECONNECT => {
                self.client.disconnect();
                self.on_disconnected();
                self.begin_auto_connect();
            }
            ACTION_LATENCY_TOGGLE => {
                let next = !self.low_lag.unwrap_or(false);
                self.set_low_lag(next);
            }
            ACTION_FLYOUT_SHOWN => self.refresh_state(),
            a if (ACTION_BASS_LEVEL_BASE..=ACTION_BASS_LEVEL_BASE + usize::from(MAX_BASS_LEVEL))
                .contains(&a) =>
            {
                let lvl = (a - ACTION_BASS_LEVEL_BASE) as u8;
                self.bass_level = lvl;
                self.try_send(&protocol::set_enhanced_bass(self.bass_on, lvl));
            }
            _ => {}
        }
    }

    fn handle_menu_command(&mut self, cmd: usize) {
        match cmd {
            CMD_OPEN_PANEL => {
                let theme = self.theme_cache.extract();
                self.flyout.show_at_tray(theme);
            }
            CMD_RECONNECT => {
                self.client.disconnect();
                self.on_disconnected();
                self.begin_auto_connect();
            }
            CMD_CHOOSE_DEVICE => self.choose_device(),
            CMD_CHECK_UPDATES => {
                if self.updating.swap(true, Ordering::AcqRel) {
                    self.tray
                        .notify("CMF Tray", "Проверка обновлений уже выполняется…", false);
                    return;
                }
                updater::spawn_update_check(
                    self.hwnd.0 as isize,
                    WM_APP_UPDATE_EVENT,
                    Arc::clone(&self.update_events),
                    Arc::clone(&self.updating),
                );
            }
            CMD_AUTOSTART => tray::set_autostart(!tray::is_autostart()),
            CMD_QUIT => {
                self.client.disconnect();
                self.tray.remove();
                unsafe {
                    PostQuitMessage(0);
                }
            }
            _ => {}
        }
    }

    fn drain_update_events(&mut self) {
        let drained: Vec<UpdateEvent> = self
            .update_events
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();

        for ev in drained {
            match ev {
                UpdateEvent::UpToDate(v) => {
                    self.tray.notify(
                        "CMF Tray",
                        &format!("Установлена последняя версия (v{v})."),
                        false,
                    );
                    flyout::trim_working_set();
                }
                UpdateEvent::Downloading(tag) => {
                    self.tray.notify(
                        "CMF Tray",
                        &format!("Найдена версия {tag} — скачиваю обновление…"),
                        false,
                    );
                }
                UpdateEvent::ReadyToRestart { exe_path, .. } => {
                    self.client.disconnect();
                    self.tray.remove();
                    if let Some(h) = self.mutex.take() {
                        unsafe {
                            let _ = CloseHandle(h);
                        }
                    }
                    let _ = std::process::Command::new(&exe_path).arg("--updated").spawn();
                    unsafe {
                        PostQuitMessage(0);
                    }
                    return;
                }
                UpdateEvent::OpenBrowser { tag, url } => {
                    self.tray.notify(
                        "CMF Tray",
                        &format!("Доступна версия {tag}. Открываю страницу загрузки…"),
                        false,
                    );
                    updater::open_url_in_browser(&url);
                    flyout::trim_working_set();
                }
                UpdateEvent::Error(msg) => {
                    self.tray.notify("CMF Tray", &msg, true);
                    flyout::trim_working_set();
                }
            }
        }
    }

    fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_TRAY => {
                let ev = (lparam.0 & 0xFFFF) as u32;
                if ev == WM_LBUTTONUP {
                    self.context_menu.hide();
                    let theme = self.theme_cache.extract();
                    self.flyout.toggle_at_tray(theme);
                } else if ev == WM_RBUTTONUP {
                    self.flyout.hide();
                    let theme = self.theme_cache.extract();
                    let name = self
                        .device
                        .as_ref()
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| "CMF Buds".to_string());
                    self.context_menu.show_at_cursor(ContextMenuState {
                        connected: self.client.is_connected(),
                        device_name: name,
                        autostart: tray::is_autostart(),
                        checking_updates: self.updating.load(Ordering::Acquire),
                        theme,
                    });
                }
                Some(LRESULT(0))
            }
            WM_APP_BT_EVENT => {
                self.drain_bt_events();
                Some(LRESULT(0))
            }
            WM_APP_UPDATE_EVENT => {
                self.drain_update_events();
                Some(LRESULT(0))
            }
            WM_APP_FLYOUT_ACTION => {
                self.handle_flyout_action(wparam.0);
                Some(LRESULT(0))
            }
            WM_APP_MENU_ACTION => {
                self.handle_menu_command(wparam.0);
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_BATTERY => {
                        if self.client.is_connected() {
                            self.try_send(&protocol::read_battery());
                        }
                    }
                    TIMER_STATE => {
                        if self.client.is_connected() {
                            self.try_send(&protocol::read_anc());
                        }
                    }
                    TIMER_RECONNECT => {
                        if !self.client.is_connected() {
                            self.begin_auto_connect();
                        }
                    }
                    TIMER_DELAYED_ANC => unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_DELAYED_ANC);
                        if self.client.is_connected() {
                            self.try_send(&protocol::read_anc());
                        }
                    },
                    TIMER_DELAYED_LATENCY => unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_DELAYED_LATENCY);
                        if self.client.is_connected() {
                            self.try_send(&protocol::read_latency());
                        }
                    },
                    _ => {}
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

unsafe extern "system" fn main_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App };
    if !ptr.is_null() {
        let app = unsafe { &mut *ptr };
        if let Some(res) = app.handle_message(msg, wparam, lparam) {
            return res;
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    // CLI helpers (do not touch tray, mutex, or Bluetooth)
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == "--export-ico" {
        if let Err(e) = sprites::export_app_ico(&args[2]) {
            eprintln!("ICO export error: {e}");
            unsafe { CoUninitialize() };
            std::process::exit(1);
        }
        unsafe { CoUninitialize() };
        return;
    }
    if args.len() >= 3 && args[1] == "--render-preview" {
        let dir = std::path::Path::new(&args[2]);
        let _ = std::fs::create_dir_all(dir);
        let p_pc = dir.join("preview_flyout_pc.png");
        let p_ph = dir.join("preview_flyout_phone.png");
        let p_dc = dir.join("preview_flyout_disconnected.png");
        let p_menu = dir.join("preview_menu.png");
        let p_picker = dir.join("preview_picker.png");
        let p_icons = dir.join("preview_icons.png");
        let res = flyout::render_flyout_preview_png(p_pc.to_str().unwrap_or(""), false, true)
            .and_then(|()| {
                flyout::render_flyout_preview_png(p_ph.to_str().unwrap_or(""), true, true)
            })
            .and_then(|()| {
                flyout::render_flyout_preview_png(p_dc.to_str().unwrap_or(""), false, false)
            })
            .and_then(|()| menu::render_menu_preview_png(p_menu.to_str().unwrap_or("")))
            .and_then(|()| picker::render_picker_preview_png(p_picker.to_str().unwrap_or("")))
            .and_then(|()| sprites::render_icons_preview_png(p_icons.to_str().unwrap_or("")));
        if let Err(e) = res {
            eprintln!("Preview error: {e}");
            unsafe { CoUninitialize() };
            std::process::exit(1);
        }
        unsafe { CoUninitialize() };
        return;
    }

    let just_updated = args.iter().any(|a| a == "--updated");
    updater::cleanup_old_binary(just_updated);

    // Single-instance guard (distinct mutex name so it won't collide with C# testing)
    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\CmfTray_Rust_SingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if let Ok(h) = mutex {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
        unsafe { CoUninitialize() };
        return;
    }

    let class_name = w!("CmfTrayMainHiddenClass");
    let hwnd = unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_wndproc),
            hInstance: hinst,
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        CreateWindowExW(
            Default::default(),
            class_name,
            w!("CmfTray"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )
    };

    let Ok(hwnd) = hwnd else {
        if let Ok(h) = mutex {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
        unsafe { CoUninitialize() };
        return;
    };

    let icons = match TrayIcons::create(32) {
        Ok(ic) => ic,
        Err(_) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
                if let Ok(h) = mutex {
                    let _ = CloseHandle(h);
                }
                CoUninitialize();
            }
            return;
        }
    };

    let tray = TrayIcon::add(hwnd, WM_APP_TRAY, icons.disconnected, "CMF Tray — отключено");
    if just_updated {
        tray.notify(
            "CMF Tray",
            &format!("Обновлено до версии v{}.", updater::CURRENT_VERSION),
            false,
        );
    }
    let mut flyout = match FlyoutWindow::create(hwnd, WM_APP_FLYOUT_ACTION) {
        Ok(f) => f,
        Err(_) => {
            tray.remove();
            unsafe {
                let _ = DestroyWindow(hwnd);
                if let Ok(h) = mutex {
                    let _ = CloseHandle(h);
                }
                CoUninitialize();
            }
            return;
        }
    };
    let context_menu = match ContextMenu::create(hwnd, WM_APP_MENU_ACTION) {
        Ok(m) => m,
        Err(_) => {
            tray.remove();
            unsafe {
                let _ = DestroyWindow(hwnd);
                if let Ok(h) = mutex {
                    let _ = CloseHandle(h);
                }
                CoUninitialize();
            }
            return;
        }
    };

    let mut theme_cache = ThemeCache::default();
    let initial_theme = theme_cache.extract();
    flyout.set_theme(initial_theme);
    flyout.state_mut().phone_audio = audio::is_muted();
    flyout::trim_working_set();

    let mut app = Box::new(App {
        hwnd,
        icons,
        tray,
        flyout,
        context_menu,
        client: Arc::new(RfcommClient::new()),
        events: Arc::new(Mutex::new(VecDeque::new())),
        theme_cache,
        connecting: Arc::new(AtomicBool::new(false)),
        updating: Arc::new(AtomicBool::new(false)),
        update_events: Arc::new(Mutex::new(VecDeque::new())),
        mutex: mutex.ok(),
        device: None,
        battery: BatteryState::default(),
        anc: None,
        bass_on: false,
        bass_level: 0,
        low_lag: None,
        phone_audio: audio::is_muted(),
        warned_low_battery: false,
    });

    let app_ptr = app.as_mut() as *mut App;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
        let _ = SetTimer(Some(hwnd), TIMER_BATTERY, 5 * 60 * 1000, None);
        let _ = SetTimer(Some(hwnd), TIMER_STATE, 4 * 1000, None);
        let _ = SetTimer(Some(hwnd), TIMER_RECONNECT, 6 * 1000, None);
    }

    // Immediate initial auto-connect
    app.begin_auto_connect();

    // Standard Win32 message loop (0% CPU while idle)
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let remaining_mutex = app.mutex.take();
        drop(app);
        let _ = DestroyWindow(hwnd);
        if let Some(h) = remaining_mutex {
            let _ = CloseHandle(h);
        }
        CoUninitialize();
    }
}
