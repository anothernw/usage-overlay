#![windows_subsystem = "windows"]

mod config;
mod providers;
mod render;
mod time;

use config::Config;
use providers::Kind;
use render::{wide, Button, Section, View};
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_RESULT: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_SHOW_OVERLAY: u32 = WM_APP + 3;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_TOPMOST: usize = 1;
const TIMER_CLICK_THROUGH: usize = 2;

const CMD_REFRESH: usize = 1;
const CMD_SHOW: usize = 2;
const CMD_CLICK_THROUGH: usize = 3;
const CMD_AUTOSTART: usize = 4;
const CMD_CONFIG: usize = 5;
const CMD_EXIT: usize = 6;
const CMD_COMPACT: usize = 7;
const CMD_PROVIDER: usize = 10;
const CMD_OPACITY: usize = 100;

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_NAME: &str = "UsageOverlay";

struct App {
    config: Config,
    sections: Vec<Section>,
    refresh: Sender<()>,
    icon: HICON,
    taskbar_created: u32,
    hover: Option<Button>,
    dragging: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Pinjam state sebentar. Jangan memanggil API yang mengirim pesan jendela dari
/// dalam `f`, karena `wndproc` bisa masuk lagi dan meminjam state yang sama.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.borrow_mut().as_mut().map(f))
}

fn main() {
    let config = Config::load();
    if std::env::args().any(|a| a == "--dump") {
        return dump(&config);
    }
    unsafe {
        CreateMutexW(
            null(),
            0,
            wide("Local\\UsageOverlay.SingleInstance").as_ptr(),
        );
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Sudah berjalan: munculkan panelnya, mungkin tadi ditutup.
            let other = FindWindowW(wide(APP_NAME).as_ptr(), null());
            if !other.is_null() {
                PostMessageW(other, WM_SHOW_OVERLAY, 0, 0);
            }
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        render::startup();
        run(config);
    }
}

/// `usage-overlay --dump | more`: cetak hasil sekali tanpa membuka jendela.
fn dump(config: &Config) {
    for kind in Kind::ALL {
        match kind.locate(config) {
            Some(exe) => println!(
                "{} [{}]\n  {:?}",
                kind.name(),
                exe.display(),
                kind.fetch(&exe)
            ),
            None => println!("{}: tidak ditemukan", kind.name()),
        }
    }
}

unsafe fn run(config: Config) {
    let instance = GetModuleHandleW(null());
    let class = wide(APP_NAME);
    let mut wc: WNDCLASSW = std::mem::zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = instance;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class.as_ptr(),
        wide("Usage Overlay").as_ptr(),
        WS_POPUP,
        0,
        0,
        1,
        1,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return;
    }

    let (refresh, requests) = channel();
    let sections = Kind::ALL
        .into_iter()
        .filter(|k| k.locate(&config).is_some())
        .map(new_section)
        .collect();
    let worker_config = config.clone();
    let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
    APP.with(|a| {
        *a.borrow_mut() = Some(App {
            config,
            sections,
            refresh,
            icon: null_mut(),
            taskbar_created,
            hover: None,
            dragging: false,
        })
    });

    redraw(hwnd);
    update_tray(hwnd, NIM_ADD);
    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    apply_click_through(hwnd);
    SetTimer(hwnd, TIMER_TOPMOST, 30_000, None);

    let target = hwnd as isize;
    std::thread::spawn(move || worker(worker_config, requests, target));

    let mut msg = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

fn new_section(kind: Kind) -> Section {
    Section {
        kind,
        limits: Vec::new(),
        updated: None,
        error: None,
    }
}

type Fetched = (Kind, Result<Vec<providers::Limit>, String>);

/// Mengambil data semua agent secara paralel, lalu tidur sampai jadwal berikutnya.
fn worker(config: Config, requests: Receiver<()>, hwnd: isize) {
    let interval = Duration::from_secs(config.interval_minutes.clamp(1, 1440) * 60);
    loop {
        std::thread::scope(|scope| {
            // Lokasi dicari ulang tiap kali karena path berubah saat agent diperbarui.
            let found: Vec<(Kind, PathBuf)> = Kind::ALL
                .into_iter()
                .filter_map(|k| Some((k, k.locate(&config)?)))
                .collect();
            for (kind, exe) in found {
                scope.spawn(move || {
                    let result: Box<Fetched> = Box::new((kind, kind.fetch(&exe)));
                    let ptr = Box::into_raw(result);
                    unsafe {
                        if PostMessageW(hwnd as HWND, WM_RESULT, 0, ptr as LPARAM) == 0 {
                            drop(Box::from_raw(ptr));
                        }
                    }
                });
            }
        });
        // Buang permintaan yang menumpuk selama pengambilan berlangsung.
        while requests.try_recv().is_ok() {}
        if requests.recv_timeout(interval) == Err(RecvTimeoutError::Disconnected) {
            return;
        }
    }
}

fn apply((kind, result): Fetched) {
    with(|a| {
        if !a.sections.iter().any(|s| s.kind == kind) {
            a.sections.push(new_section(kind));
            a.sections.sort_by_key(|s| s.kind as u8);
        }
        let Some(s) = a.sections.iter_mut().find(|s| s.kind == kind) else {
            return;
        };
        match result {
            Ok(limits) => {
                s.limits = limits;
                s.updated = Some(time::Local::now());
                s.error = None;
            }
            // Data lama tetap tampil, ditandai dengan jam pengambilannya.
            Err(e) => s.error = Some(e),
        }
    });
}

fn visible(a: &App) -> Vec<Section> {
    let shown = |s: &&Section| !a.config.hidden.iter().any(|h| h == s.kind.name());
    a.sections.iter().filter(shown).cloned().collect()
}

unsafe fn scale(hwnd: HWND) -> f32 {
    GetDpiForWindow(hwnd).max(96) as f32 / 96.0
}

unsafe fn view(hwnd: HWND) -> Option<View> {
    let scale = scale(hwnd);
    with(|a| View {
        sections: visible(a),
        compact: a.config.compact,
        click_through: a.config.click_through,
        hover: a.hover,
        scale,
        opacity_percent: a.config.opacity_percent,
    })
}

unsafe fn redraw(hwnd: HWND) {
    if let Some(view) = view(hwnd) {
        render::draw(hwnd, &view, target_position(hwnd, view.size()));
    }
}

unsafe fn window_rect(hwnd: HWND) -> RECT {
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut r);
    r
}

unsafe fn monitor_rect(r: &RECT) -> RECT {
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromRect(r, MONITOR_DEFAULTTONEAREST), &mut mi);
    mi.rcMonitor
}

/// Pojok kiri atas panel berukuran `w` x `h`, dihitung dari pojok jangkar dan
/// digeser bila keluar layar, misalnya karena monitor kedua dicabut.
unsafe fn target_position(hwnd: HWND, (w, h): (i32, i32)) -> (i32, i32) {
    let config = with(|a| {
        (
            a.dragging,
            a.config.position,
            a.config.anchor_right,
            a.config.anchor_bottom,
        )
    });
    let Some((dragging, position, right, bottom)) = config else {
        return (0, 0);
    };
    if dragging {
        let r = window_rect(hwnd);
        return (r.left, r.top);
    }
    let ((ax, ay), right, bottom) = match position {
        Some(p) => (p, right, bottom),
        None => {
            let mut area: RECT = std::mem::zeroed();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut _ as _, 0);
            ((area.right - 16, area.bottom - 16), true, true)
        }
    };
    let x = if right { ax - w } else { ax };
    let y = if bottom { ay - h } else { ay };
    let m = monitor_rect(&RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    });
    (
        x.min(m.right - w).max(m.left),
        y.min(m.bottom - h).max(m.top),
    )
}

/// Setelah diseret, jangkarkan panel ke pojoknya yang paling dekat tepi layar.
unsafe fn save_position(hwnd: HWND) {
    let r = window_rect(hwnd);
    let m = monitor_rect(&r);
    let right = r.left + r.right > m.left + m.right;
    let bottom = r.top + r.bottom > m.top + m.bottom;
    with(|a| {
        let x = if right { r.right } else { r.left };
        let y = if bottom { r.bottom } else { r.top };
        a.config.position = Some((x, y));
        a.config.anchor_right = right;
        a.config.anchor_bottom = bottom;
        a.config.save();
    });
}

unsafe fn button_at(hwnd: HWND, x: i32, y: i32) -> Option<Button> {
    view(hwnd)?.button_at(x, y)
}

unsafe fn set_hover(hwnd: HWND, hover: Option<Button>) {
    if with(|a| std::mem::replace(&mut a.hover, hover)) != Some(hover) {
        redraw(hwnd);
    }
    if hover.is_some() {
        let mut track = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        TrackMouseEvent(&mut track);
    }
}

fn point(lp: LPARAM) -> (i32, i32) {
    (lp as i16 as i32, (lp >> 16) as i16 as i32)
}

/// Nyalakan atau matikan pemantau kursor sesuai pengaturan klik tembus.
unsafe fn apply_click_through(hwnd: HWND) {
    if with(|a| a.config.click_through) == Some(true) {
        SetTimer(hwnd, TIMER_CLICK_THROUGH, 80, None);
    } else {
        KillTimer(hwnd, TIMER_CLICK_THROUGH);
    }
    update_click_through(hwnd);
}

/// WS_EX_TRANSPARENT berlaku untuk seluruh jendela, jadi dilepas sementara saat
/// kursor berada di baris judul. Dengan begitu panel tetap bisa diseret,
/// diringkas, dan ditutup, sedangkan klik pada isinya tembus ke aplikasi di bawah.
unsafe fn update_click_through(hwnd: HWND) {
    let Some(view) = view(hwnd) else { return };
    if with(|a| a.dragging) == Some(true) {
        return;
    }
    let (mut p, r) = (POINT { x: 0, y: 0 }, window_rect(hwnd));
    // Gagal misalnya saat layar terkunci; pertahankan keadaan terakhir.
    if GetCursorPos(&mut p) == 0 {
        return;
    }
    let on = view.click_through && !view.in_title(p.x - r.left, p.y - r.top);
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let flag = WS_EX_TRANSPARENT as isize;
    let wanted = if on { style | flag } else { style & !flag };
    if wanted != style {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
        if on {
            set_hover(hwnd, None);
        }
    }
}

unsafe fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data
}

unsafe fn update_tray(hwnd: HWND, action: NOTIFY_ICON_MESSAGE) {
    let sections = with(|a| visible(a)).unwrap_or_default();
    let lowest = |s: &Section| s.limits.iter().map(|l| l.remaining).reduce(f32::min);
    let icon = render::tray_icon(sections.iter().filter_map(lowest).reduce(f32::min));
    let lines: Vec<String> = sections
        .iter()
        .filter_map(|s| Some(format!("{}: sisa {}%", s.kind.name(), lowest(s)?.floor())))
        .collect();
    let tip = if lines.is_empty() {
        "Usage Overlay".into()
    } else {
        lines.join("\n")
    };

    let mut data = tray_data(hwnd);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = icon;
    for (dst, src) in data.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *dst = src;
    }
    Shell_NotifyIconW(action, &data);
    if let Some(old) = with(|a| std::mem::replace(&mut a.icon, icon)) {
        if !old.is_null() {
            DestroyIcon(old);
        }
    }
}

unsafe fn autostart_enabled() -> bool {
    let (key, name) = (wide(RUN_KEY), wide(APP_NAME));
    let flags = RRF_RT_REG_SZ;
    RegGetValueW(
        HKEY_CURRENT_USER,
        key.as_ptr(),
        name.as_ptr(),
        flags,
        null_mut(),
        null_mut(),
        null_mut(),
    ) == 0
}

unsafe fn toggle_autostart() {
    let (key, name) = (wide(RUN_KEY), wide(APP_NAME));
    if autostart_enabled() {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
    } else if let Ok(exe) = std::env::current_exe() {
        let value = wide(&format!("\"{}\"", exe.display()));
        let bytes = (value.len() * 2) as u32;
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr() as _,
            bytes,
        );
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let Some((config, detected)) = with(|a| {
        (
            a.config.clone(),
            a.sections.iter().map(|s| s.kind).collect::<Vec<_>>(),
        )
    }) else {
        return;
    };
    let check = |on: bool| if on { MF_CHECKED } else { 0 };
    let menu = CreatePopupMenu();
    let add = |menu: HMENU, id: usize, flags: u32, text: &str| {
        AppendMenuW(menu, MF_STRING | flags, id, wide(text).as_ptr());
    };
    let separator = || {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    };
    add(menu, CMD_REFRESH, 0, "Perbarui sekarang");
    add(
        menu,
        CMD_SHOW,
        check(IsWindowVisible(hwnd) != 0),
        "Tampilkan overlay",
    );
    add(
        menu,
        CMD_COMPACT,
        check(config.compact),
        "Mode ringkas (5 jam saja)",
    );
    separator();
    for (i, kind) in Kind::ALL.into_iter().enumerate() {
        if detected.contains(&kind) {
            let on = !config.hidden.iter().any(|h| h == kind.name());
            add(menu, CMD_PROVIDER + i, check(on), kind.name());
        } else {
            add(
                menu,
                0,
                MF_GRAYED,
                &format!("{} (tidak ditemukan)", kind.name()),
            );
        }
    }
    separator();
    let opacity = CreatePopupMenu();
    for p in [100u8, 90, 75, 60, 45] {
        add(
            opacity,
            CMD_OPACITY + p as usize,
            check(config.opacity_percent == p),
            &format!("{p}%"),
        );
    }
    AppendMenuW(menu, MF_POPUP, opacity as usize, wide("Opasitas").as_ptr());
    add(
        menu,
        CMD_CLICK_THROUGH,
        check(config.click_through),
        "Klik tembus (kecuali baris atas)",
    );
    add(
        menu,
        CMD_AUTOSTART,
        check(autostart_enabled()),
        "Jalankan saat Windows mulai",
    );
    add(menu, CMD_CONFIG, 0, "Buka folder konfigurasi");
    separator();
    add(menu, CMD_EXIT, 0, "Keluar");

    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    SetForegroundWindow(hwnd); // agar menu tertutup saat klik di luar
    let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
    let id = TrackPopupMenu(menu, flags, p.x, p.y, 0, hwnd, null());
    DestroyMenu(menu);
    handle_command(hwnd, id as usize);
}

unsafe fn handle_command(hwnd: HWND, id: usize) {
    match id {
        CMD_REFRESH => {
            with(|a| a.refresh.send(()));
        }
        CMD_SHOW => toggle_visible(hwnd),
        CMD_COMPACT => {
            with(|a| {
                a.config.compact = !a.config.compact;
                a.hover = None;
                a.config.save();
            });
            redraw(hwnd);
        }
        CMD_CLICK_THROUGH => {
            with(|a| {
                a.config.click_through = !a.config.click_through;
                a.config.save();
            });
            redraw(hwnd);
            apply_click_through(hwnd);
        }
        CMD_AUTOSTART => toggle_autostart(),
        CMD_CONFIG => {
            with(|a| a.config.save());
            let dir = wide(&config::dir().to_string_lossy());
            ShellExecuteW(
                null_mut(),
                wide("open").as_ptr(),
                dir.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
        CMD_EXIT => {
            DestroyWindow(hwnd);
        }
        CMD_PROVIDER..=12 => {
            let name = Kind::ALL[id - CMD_PROVIDER].name();
            with(|a| {
                let hidden = &mut a.config.hidden;
                match hidden.iter().position(|h| h == name) {
                    Some(i) => drop(hidden.remove(i)),
                    None => hidden.push(name.into()),
                }
                a.config.save();
            });
            redraw(hwnd);
            update_tray(hwnd, NIM_MODIFY);
        }
        CMD_OPACITY..=200 => {
            with(|a| {
                a.config.opacity_percent = (id - CMD_OPACITY) as u8;
                a.config.save();
            });
            redraw(hwnd);
        }
        _ => {}
    }
}

unsafe fn toggle_visible(hwnd: HWND) {
    let command = if IsWindowVisible(hwnd) != 0 {
        SW_HIDE
    } else {
        SW_SHOWNOACTIVATE
    };
    ShowWindow(hwnd, command);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // Selain tombol, seluruh panel berperilaku seperti title bar agar bisa diseret.
        WM_NCHITTEST => {
            let ((x, y), r) = (point(lp), window_rect(hwnd));
            let on_button = button_at(hwnd, x - r.left, y - r.top).is_some();
            return if on_button { HTCLIENT } else { HTCAPTION } as LRESULT;
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lp);
            set_hover(hwnd, button_at(hwnd, x, y));
        }
        WM_MOUSELEAVE => set_hover(hwnd, None),
        WM_LBUTTONUP => {
            let (x, y) = point(lp);
            match button_at(hwnd, x, y) {
                Some(Button::Compact) => handle_command(hwnd, CMD_COMPACT),
                // Hanya menyembunyikan; pemantauan jalan terus dan ikon tray tetap ada.
                Some(Button::Close) => {
                    ShowWindow(hwnd, SW_HIDE);
                    set_hover(hwnd, None);
                }
                None => {}
            }
        }
        WM_SHOW_OVERLAY => {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        WM_NCRBUTTONUP | WM_RBUTTONUP => show_menu(hwnd),
        WM_NCLBUTTONDBLCLK => handle_command(hwnd, CMD_REFRESH),
        WM_TRAY => match lp as u32 {
            WM_LBUTTONUP => toggle_visible(hwnd),
            WM_RBUTTONUP => show_menu(hwnd),
            _ => {}
        },
        WM_RESULT => {
            apply(*Box::from_raw(lp as *mut Fetched));
            redraw(hwnd);
            update_tray(hwnd, NIM_MODIFY);
        }
        WM_ENTERSIZEMOVE => {
            with(|a| a.dragging = true);
        }
        WM_EXITSIZEMOVE => {
            with(|a| a.dragging = false);
            save_position(hwnd);
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => redraw(hwnd),
        WM_TIMER if wp == TIMER_CLICK_THROUGH => update_click_through(hwnd),
        // Aplikasi topmost lain bisa menutupi overlay; naikkan lagi secara berkala.
        WM_TIMER => {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
        }
        WM_DESTROY => {
            Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
            PostQuitMessage(0);
        }
        _ if with(|a| a.taskbar_created) == Some(msg) => update_tray(hwnd, NIM_ADD),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}
