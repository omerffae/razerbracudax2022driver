use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, ShellExecuteW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR,
    NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::events::AppEvent;
use crate::model::{ConnectionStatus, EQ_CUSTOM, EQ_FLAT, EQ_GAME, EQ_MOVIE, EQ_MUSIC};

const WM_APP: u32 = 0x8000;
const WM_TRAY: u32 = WM_APP + 1;
const WM_APP_UPDATE: u32 = WM_APP + 2;
const WM_APP_NOTIFY: u32 = WM_APP + 3;

const TRAY_UID: u32 = 1;

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_TX: OnceLock<Mutex<Sender<AppEvent>>> = OnceLock::new();
static TRAY_MODEL: OnceLock<Mutex<TrayModel>> = OnceLock::new();
static TRAY_NOTIFY: OnceLock<Mutex<Option<(String, String, u32)>>> = OnceLock::new();

#[derive(Clone)]
pub struct TrayModel {
    pub battery_percent: Option<i32>,
    pub is_charging: bool,
    pub status: ConnectionStatus,
    pub low_threshold: i32,
    pub ceren: bool,
    pub audio_out_available: bool,
    pub audio_out_muted: bool,
    pub audio_out_volume: i32,
    pub eq_preset: u8,
    pub online: bool,
    pub mic_hw_muted: bool,
    pub mic_muted: bool,
    pub low_notify_enabled: bool,
    pub full_notify_enabled: bool,
    pub status_label: String,
    pub tooltip: String,
}

impl Default for TrayModel {
    fn default() -> Self {
        Self {
            battery_percent: None,
            is_charging: false,
            status: ConnectionStatus::DongleNotFound,
            low_threshold: 20,
            ceren: false,
            audio_out_available: false,
            audio_out_muted: false,
            audio_out_volume: 0,
            eq_preset: EQ_FLAT,
            online: false,
            mic_hw_muted: false,
            mic_muted: false,
            low_notify_enabled: true,
            full_notify_enabled: true,
            status_label: "USB Alıcı Takılı Değil".into(),
            tooltip: "Razer Barracuda X (2022)".into(),
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn write_fixed(dst: &mut [u16], s: &str) {
    for v in dst.iter_mut() {
        *v = 0;
    }
    for (i, ch) in s.encode_utf16().enumerate() {
        if i + 1 >= dst.len() {
            break;
        }
        dst[i] = ch;
    }
}

pub fn model() -> TrayModel {
    TRAY_MODEL
        .get_or_init(|| Mutex::new(TrayModel::default()))
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default()
}

pub fn update_model(new_model: TrayModel) {
    if let Some(m) = TRAY_MODEL.get() {
        if let Ok(mut guard) = m.lock() {
            *guard = new_model;
        }
    }
    post(WM_APP_UPDATE);
}

pub fn notify(title: &str, message: &str, info_flags: u32) {
    if let Some(q) = TRAY_NOTIFY.get() {
        if let Ok(mut guard) = q.lock() {
            *guard = Some((title.to_string(), message.to_string(), info_flags));
        }
    }
    post(WM_APP_NOTIFY);
}

fn post(msg: u32) {
    let hwnd = TRAY_HWND.load(Ordering::SeqCst) as HWND;
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, msg, 0, 0);
        }
    }
}

/// Opens a file/folder/URL with the default Windows handler.
pub fn shell_open(target: &str) {
    let op = wide("open");
    let tgt = wide(target);
    unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            tgt.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

unsafe fn send_event(ev: AppEvent) {
    if let Some(tx) = TRAY_TX.get() {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(ev);
        }
    }
}

unsafe fn show_context_menu(hwnd: HWND, model: &TrayModel) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let mut add = |flags: u32, id: usize, text: &str| {
        let w = wide(text);
        AppendMenuW(menu, flags, id, w.as_ptr());
    };
    add(MF_STRING | MF_GRAYED, 1, &format!("Barracuda X • {}", model.status_label));
    add(MF_SEPARATOR, 0, "");
    add(MF_STRING, 2, "Kontrol Panelini Aç");
    let eq_flags = if model.online { MF_POPUP } else { MF_POPUP | MF_GRAYED };
    let eq_menu = CreatePopupMenu();
    for (id, preset, label) in [
        (10usize, EQ_FLAT, "Düz (Varsayılan)"),
        (11, EQ_GAME, "Oyun"),
        (12, EQ_MUSIC, "Müzik"),
        (13, EQ_MOVIE, "Sinema"),
        (14, EQ_CUSTOM, "Özel EQ"),
    ] {
        let w = wide(label);
        let flags = MF_STRING | if model.eq_preset == preset { MF_CHECKED } else { 0 };
        AppendMenuW(eq_menu, flags as u32, id, w.as_ptr());
    }
    let eq_label = wide("Hazır EQ Profili");
    AppendMenuW(menu, eq_flags as u32, eq_menu as usize, eq_label.as_ptr());
    add(
        MF_STRING,
        20,
        if model.audio_out_muted {
            "Çıkış Sesini Aç"
        } else {
            "Çıkış Sesini Sessize Al"
        },
    );
    add(
        MF_STRING,
        21,
        if model.mic_hw_muted {
            "Mikrofon Kapalı (Kulaklık Tuşu)"
        } else if model.mic_muted {
            "Mikrofonu Aç"
        } else {
            "Mikrofonu Sessize Al"
        },
    );
    add(MF_STRING, 30, "Bağlantıyı Yenile");
    add(MF_SEPARATOR, 0, "");
    add(MF_STRING, 40, "Çıkış");

    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenuEx(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        hwnd,
        null(),
    );
    PostMessageW(hwnd, 0 /* WM_NULL */, 0, 0);
    DestroyMenu(menu);

    match cmd as usize {
        2 => send_event(AppEvent::TrayShow),
        10 => send_event(AppEvent::TrayEqPreset(EQ_FLAT)),
        11 => send_event(AppEvent::TrayEqPreset(EQ_GAME)),
        12 => send_event(AppEvent::TrayEqPreset(EQ_MUSIC)),
        13 => send_event(AppEvent::TrayEqPreset(EQ_MOVIE)),
        14 => send_event(AppEvent::TrayEqPreset(EQ_CUSTOM)),
        20 => send_event(AppEvent::TrayToggleOutputMute),
        21 => send_event(AppEvent::TrayToggleMicMute),
        30 => send_event(AppEvent::TrayRefresh),
        40 => send_event(AppEvent::TrayExit),
        _ => {}
    }
}

// ------------------------- icon rendering -------------------------

const ICON_SIZE: usize = 32;

struct Canvas {
    px: Vec<u32>, // 0xAARRGGBB, stored as BGRA bytes in memory
}

impl Canvas {
    fn new() -> Self {
        Self { px: vec![0; ICON_SIZE * ICON_SIZE] }
    }
    fn blend(&mut self, x: i32, y: i32, src: u32) {
        if x < 0 || y < 0 || x >= ICON_SIZE as i32 || y >= ICON_SIZE as i32 {
            return;
        }
        let sa = ((src >> 24) & 0xFF) as f64 / 255.0;
        if sa <= 0.0 {
            return;
        }
        let idx = y as usize * ICON_SIZE + x as usize;
        if sa >= 0.999 {
            self.px[idx] = src;
            return;
        }
        let dst = self.px[idx];
        let da = ((dst >> 24) & 0xFF) as f64 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0 {
            return;
        }
        let r = (((src >> 16) & 0xFF) as f64 * sa + ((dst >> 16) & 0xFF) as f64 * da * (1.0 - sa)) / out_a;
        let g = (((src >> 8) & 0xFF) as f64 * sa + ((dst >> 8) & 0xFF) as f64 * da * (1.0 - sa)) / out_a;
        let b = ((src & 0xFF) as f64 * sa + (dst & 0xFF) as f64 * da * (1.0 - sa)) / out_a;
        let a = (out_a * 255.0).round() as u32;
        self.px[idx] = (a << 24) | ((r.round() as u32) << 16) | ((g.round() as u32) << 8) | b.round() as u32;
    }

    fn fill_rounded_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, color: u32) {
        let ix0 = x0.floor() as i32;
        let iy0 = y0.floor() as i32;
        let ix1 = x1.ceil() as i32;
        let iy1 = y1.ceil() as i32;
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let cx = x as f32 + 0.5;
                let cy = y as f32 + 0.5;
                let qx = (x0 + radius).max((cx).min(x1 - radius));
                let qy = (y0 + radius).max((cy).min(y1 - radius));
                let dx = cx - qx;
                let dy = cy - qy;
                if dx * dx + dy * dy <= radius * radius {
                    self.blend(x, y, color);
                }
            }
        }
    }

    fn fill_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: u32) {
        let ix0 = x0.round() as i32;
        let iy0 = y0.round() as i32;
        let ix1 = x1.round() as i32;
        let iy1 = y1.round() as i32;
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                self.blend(x, y, color);
            }
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: u32) {
        let ix0 = (cx - r).floor() as i32;
        let ix1 = (cx + r).ceil() as i32;
        let iy0 = (cy - r).floor() as i32;
        let iy1 = (cy + r).ceil() as i32;
        for y in iy0..iy1 {
            for x in ix0..ix1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                if dx * dx + dy * dy <= r * r {
                    self.blend(x, y, color);
                }
            }
        }
    }

    fn draw_char(&mut self, ch: char, x: i32, y: i32, scale: i32, color: u32) {
        let glyph: [u8; 5] = match ch {
            '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
            '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
            '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
            '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
            '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
            '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
            '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
            '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
            '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
            '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
            '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
            'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
            _ => [0; 5],
        };
        for (ry, row) in glyph.iter().enumerate() {
            for rx in 0..3 {
                if row & (1 << (2 - rx)) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = x + rx * scale + sx;
                            let py = y + ry as i32 * scale + sy;
                            if px >= 2 && px < 30 && py >= 2 && py < 26 {
                                self.blend(px, py, color);
                            }
                        }
                    }
                }
            }
        }
    }

    fn draw_label(&mut self, label: &str, color: u32) {
        let len = label.chars().count() as i32;
        let scale = if len >= 3 { 2 } else { 3 };
        let char_w = 3 * scale;
        let gap = scale;
        let total_w = len * char_w + (len - 1) * gap;
        let total_h = 5 * scale;
        let x0 = (ICON_SIZE as i32 - total_w) / 2;
        let y0 = 1 + (20 - total_h) / 2;
        for (i, ch) in label.chars().enumerate() {
            self.draw_char(ch, x0 + i as i32 * (char_w + gap), y0, scale, color);
        }
    }
}

fn create_hicon(canvas: &Canvas) -> HICON {
    unsafe {
        let hdc: HDC = GetDC(null_mut());
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = ICON_SIZE as i32;
        bmi.bmiHeader.biHeight = -(ICON_SIZE as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB as u32;

        let mut bits: *mut c_void = null_mut();
        let color_bmp: HBITMAP = CreateDIBSection(
            hdc,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            null_mut(),
            0,
        );
        ReleaseDC(null_mut(), hdc);
        if color_bmp.is_null() || bits.is_null() {
            return null_mut();
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u32, ICON_SIZE * ICON_SIZE);
        for (i, p) in canvas.px.iter().enumerate() {
            // convert 0xAARRGGBB to memory BGRA bytes
            let a = (p >> 24) & 0xFF;
            let r = (p >> 16) & 0xFF;
            let g = (p >> 8) & 0xFF;
            let b = p & 0xFF;
            dst[i] = (a << 24) | (r << 16) | (g << 8) | b;
        }
        // On little-endian, u32 = A<<24|R<<16|G<<8|B is stored as B,G,R,A -> correct for DIB.
        let mask_bmp = CreateBitmap(ICON_SIZE as i32, ICON_SIZE as i32, 1, 1, null());
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(mask_bmp as _);
        DeleteObject(color_bmp as _);
        icon
    }
}

fn render_icon(canvas: &mut Canvas, model: &TrayModel) {
    let ceren = model.ceren;
    let healthy = if ceren { 0xFFEC4899 } else { 0xFF44D62C };
    let charging_accent = if ceren { 0xFF0284C7 } else { 0xFF38BDF8 };
    let accent = match model.status {
        ConnectionStatus::Charging => charging_accent,
        ConnectionStatus::Connected => match model.battery_percent {
            Some(p) if p <= model.low_threshold => 0xFFEF4444,
            Some(p) if p <= (model.low_threshold + 15).max(35) => 0xFFF59E0B,
            _ => healthy,
        },
        ConnectionStatus::Sleeping => 0xFFF59E0B,
        _ => 0xFF8C8291,
    };
    let bg = if ceren { 0xFFF8F5FA } else { 0xEE0F1217 };
    let track = if ceren { 0x5FEC4899 } else { 0x37FFFFFF };
    let fg_text = if model.is_charging {
        if ceren { 0xFF0284C7 } else { 0xFF7DD3FC }
    } else if ceren {
        0xFF3B182C
    } else {
        0xFFFFFFFF
    };

    *canvas = Canvas::new();
    canvas.fill_rounded_rect(1.5, 1.5, 30.5, 30.5, 7.0, accent);
    canvas.fill_rounded_rect(3.5, 3.5, 28.5, 28.5, 5.5, bg);

    if let Some(pct) = model.battery_percent {
        let bar_max = 22.0f32;
        let bar_w = (bar_max * (pct.clamp(0, 100) as f32) / 100.0).max(2.0);
        canvas.fill_rect(5.0, 25.5, 5.0 + bar_max, 28.0, track);
        canvas.fill_rect(5.0, 25.5, 5.0 + bar_w, 28.0, accent);
    }

    let label = match model.battery_percent {
        Some(p) => {
            if p >= 100 {
                "100".to_string()
            } else {
                p.to_string()
            }
        }
        None => {
            if model.status == ConnectionStatus::Sleeping {
                "Z".into()
            } else {
                "-".into()
            }
        }
    };
    canvas.draw_label(&label, fg_text);

    if model.is_charging {
        canvas.fill_circle(26.0, 6.0, 3.0, charging_accent);
    }
}

// ------------------------- window thread -------------------------

struct TrayThreadState {
    hwnd: HWND,
    hicon: HICON,
    added: bool,
    low_battery_notified: bool,
    full_charge_notified: bool,
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            let ev = (lparam & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP {
                send_event(AppEvent::TrayShow);
            } else if ev == WM_RBUTTONUP {
                let model = model();
                show_context_menu(hwnd, &model);
            }
            0
        }
        WM_APP_UPDATE => {
            let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayThreadState;
            if state_ptr.is_null() {
                return 0;
            }
            let st = &mut *state_ptr;
            let model = model();
            let mut canvas = Canvas::new();
            render_icon(&mut canvas, &model);
            let new_icon = create_hicon(&canvas);
            if !new_icon.is_null() {
                let old = st.hicon;
                st.hicon = new_icon;
                update_tray_icon(st, &model);
                if !old.is_null() {
                    DestroyIcon(old);
                }
            }
            evaluate_notifications(st, &model);
            0
        }
        WM_APP_NOTIFY => {
            let hwnd_i = hwnd;
            if let Some(q) = TRAY_NOTIFY.get() {
                if let Ok(mut guard) = q.lock() {
                    if let Some((title, message, flags)) = guard.take() {
                        show_balloon(hwnd_i, &title, &message, flags);
                    }
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn update_tray_icon(st: &mut TrayThreadState, model: &TrayModel) {
    let mut nid: NOTIFYICONDATAW = zeroed();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = st.hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = st.hicon;
    write_fixed(&mut nid.szTip, &model.tooltip);

    if !st.added {
        if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
            st.added = true;
        }
    } else {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn show_balloon(hwnd: HWND, title: &str, message: &str, flags: u32) {
    let mut nid: NOTIFYICONDATAW = zeroed();
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = flags;
    write_fixed(&mut nid.szInfoTitle, title);
    write_fixed(&mut nid.szInfo, message);
    nid.Anonymous = NOTIFYICONDATAW_0 { uTimeout: 5000 };
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn evaluate_notifications(st: &mut TrayThreadState, model: &TrayModel) {
    let Some(pct) = model.battery_percent else { return };
    if !model.online {
        return;
    }
    if model.low_notify_enabled && !model.is_charging && pct <= model.low_threshold {
        if !st.low_battery_notified {
            st.low_battery_notified = true;
            let flags = if pct <= 10 { NIIF_ERROR } else { NIIF_WARNING };
            show_balloon(
                st.hwnd,
                "Razer Barracuda X — Düşük Pil Uyarısı",
                &format!("Kulaklık pili %{} seviyesine düştü. Şarj kablosunu bağlamanız önerilir.", pct),
                flags,
            );
        }
    } else if model.is_charging || pct >= model.low_threshold + 5 {
        st.low_battery_notified = false;
    }

    if model.full_notify_enabled && model.is_charging && pct >= 100 {
        if !st.full_charge_notified {
            st.full_charge_notified = true;
            show_balloon(
                st.hwnd,
                "Razer Barracuda X — Şarj Tamamlandı",
                "Kulaklığınız %100 şarj oldu. USB-C kablosunu çıkarabilirsiniz.",
                NIIF_INFO,
            );
        }
    } else if !model.is_charging || pct < 95 {
        st.full_charge_notified = false;
    }
}

pub fn spawn(event_tx: Sender<AppEvent>) {
    let _ = TRAY_TX.set(Mutex::new(event_tx));
    let _ = TRAY_MODEL.set(Mutex::new(TrayModel::default()));
    let _ = TRAY_NOTIFY.set(Mutex::new(None));

    let (ready_tx, ready_rx) = channel::<()>();
    std::thread::Builder::new()
        .name("tray-window".into())
        .spawn(move || unsafe {
            let hinstance = GetModuleHandleW(null());
            let class_name = wide("RazerBarracudaXDriverTrayWnd");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null_mut(),
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                wide("RazerBarracudaXDriverTray").as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinstance,
                null(),
            );
            if hwnd.is_null() {
                let _ = ready_tx.send(());
                return;
            }
            let state = Box::new(TrayThreadState {
                hwnd,
                hicon: null_mut(),
                added: false,
                low_battery_notified: false,
                full_charge_notified: false,
            });
            let state_ptr = Box::into_raw(state);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            TRAY_HWND.store(hwnd as isize, Ordering::SeqCst);
            let st = &mut *state_ptr;
            let model = model();
            let mut canvas = Canvas::new();
            render_icon(&mut canvas, &model);
            st.hicon = create_hicon(&canvas);
            update_tray_icon(st, &model);
            let _ = ready_tx.send(());

            let mut msg: MSG = zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let mut nid: NOTIFYICONDATAW = zeroed();
            nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            if !st.hicon.is_null() {
                DestroyIcon(st.hicon);
            }
        })
        .ok();
    let _ = ready_rx.recv_timeout(std::time::Duration::from_secs(3));
}

pub fn show_window() {
    unsafe {
        send_event(AppEvent::TrayShow);
    }
}

pub fn shutdown() {
    let hwnd = TRAY_HWND.load(Ordering::SeqCst) as HWND;
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, 0x0010 /* WM_CLOSE */, 0, 0);
        }
    }
}
