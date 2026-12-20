use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, MSG, WH_KEYBOARD_LL,
};

use crate::events::AppEvent;
use crate::model::{
    get_binding, mods, HotkeyAction, HotkeyBinding, HotkeyBindingsConfig,
};

const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;

const VK_ESCAPE: u32 = 0x1B;

#[repr(C)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    dw_extra_info: usize,
}

struct HookState {
    enabled: bool,
    config: HotkeyBindingsConfig,
    recording: bool,
    rec_mods: u32,
    held: Vec<u32>,
    recent_seq_mods: u32,
    last_mod_tap_ms: u64,
}

static HOOK_STATE: OnceLock<Mutex<HookState>> = OnceLock::new();
static EVENT_TX: OnceLock<Mutex<Sender<AppEvent>>> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();
static HOOK_HANDLE: OnceLock<Mutex<isize>> = OnceLock::new();

fn state() -> &'static Mutex<HookState> {
    HOOK_STATE.get_or_init(|| {
        Mutex::new(HookState {
            enabled: true,
            config: HotkeyBindingsConfig::default(),
            recording: false,
            rec_mods: 0,
            held: Vec::new(),
            recent_seq_mods: 0,
            last_mod_tap_ms: 0,
        })
    })
}

fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn is_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

fn read_live_modifiers() -> u32 {
    let mut m = 0u32;
    if is_down(0x11) || is_down(0xA2) || is_down(0xA3) {
        m |= mods::CONTROL;
    }
    if is_down(0x12) || is_down(0xA4) || is_down(0xA5) {
        m |= mods::ALT;
    }
    if is_down(0x10) || is_down(0xA0) || is_down(0xA1) {
        m |= mods::SHIFT;
    }
    if is_down(0x5B) || is_down(0x5C) {
        m |= mods::WIN;
    }
    m
}

fn vk_to_modifier_bit(vk: u32) -> u32 {
    match vk {
        0x11 | 0xA2 | 0xA3 => mods::CONTROL,
        0x12 | 0xA4 | 0xA5 => mods::ALT,
        0x10 | 0xA0 | 0xA1 => mods::SHIFT,
        0x5B | 0x5C => mods::WIN,
        _ => 0,
    }
}

pub fn format_modifiers_prefix(m: u32) -> String {
    let mut parts = Vec::new();
    if m & mods::CONTROL != 0 {
        parts.push("Ctrl");
    }
    if m & mods::ALT != 0 {
        parts.push("Alt");
    }
    if m & mods::SHIFT != 0 {
        parts.push("Shift");
    }
    if m & mods::WIN != 0 {
        parts.push("Win");
    }
    parts.join(" + ")
}

pub fn format_key_name(vk: u32) -> String {
    match vk {
        0x26 => "Yukarı".into(),
        0x28 => "Aşağı".into(),
        0x25 => "Sol".into(),
        0x27 => "Sağ".into(),
        0x6B => "Num +".into(),
        0x6D => "Num -".into(),
        0x6A => "Num *".into(),
        0x6F => "Num /".into(),
        0xBB => "+".into(),
        0xBD => "-".into(),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x08 => "Backspace".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x09 => "Tab".into(),
        0x30..=0x39 => ((vk - 0x30) as u8 as char).to_string(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x14 => "CapsLock".into(),
        _ => format!("VK_{:02X}", vk),
    }
}

pub fn format_binding_from_vk(modifiers: u32, vk: u32) -> String {
    let key_name = format_key_name(vk);
    let prefix = format_modifiers_prefix(modifiers);
    if prefix.is_empty() {
        key_name
    } else {
        format!("{} + {}", prefix, key_name)
    }
}

fn find_matching_action(cfg: &HotkeyBindingsConfig, vk: u32, live: u32, seq: u32) -> Option<HotkeyAction> {
    for action in HotkeyAction::ALL {
        let b = get_binding(cfg, action);
        if b.is_assigned() && b.virtual_key == vk && b.modifiers == live {
            return Some(action);
        }
    }
    if seq != 0 {
        let combined = live | seq;
        for action in HotkeyAction::ALL {
            let b = get_binding(cfg, action);
            if b.is_assigned() && b.virtual_key == vk && b.modifiers != 0 && b.modifiers == combined {
                return Some(action);
            }
        }
    }
    None
}

fn send(ev: AppEvent) {
    if let Some(tx) = EVENT_TX.get() {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(ev);
        }
    }
}

unsafe extern "system" fn hook_callback(ncode: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if ncode >= 0 {
        let msg = wparam as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if is_down || is_up {
            let kb = &*(lparam as *const KbdLlHookStruct);
            let vk = kb.vk_code;
            if is_up {
                if let Ok(mut st) = state().lock() {
                    st.held.retain(|&k| k != vk);
                }
                return CallNextHookEx(std::ptr::null_mut(), ncode, wparam, lparam);
            }

            let Ok(mut st) = state().lock() else {
                return CallNextHookEx(std::ptr::null_mut(), ncode, wparam, lparam);
            };

            if st.recording {
                if vk == VK_ESCAPE {
                    st.recording = false;
                    st.rec_mods = 0;
                    drop(st);
                    send(AppEvent::RecordingCancelled);
                    return 1;
                }
                let mod_bit = vk_to_modifier_bit(vk);
                if mod_bit != 0 {
                    let live = read_live_modifiers() | mod_bit;
                    st.rec_mods |= live;
                    let rec_mods = st.rec_mods;
                    drop(st);
                    send(AppEvent::RecordingMods(rec_mods));
                    return 1;
                }
                let final_mods = st.rec_mods | read_live_modifiers();
                let display = format_binding_from_vk(final_mods, vk);
                st.recording = false;
                st.rec_mods = 0;
                st.held.push(vk);
                drop(st);
                send(AppEvent::RecordingDone {
                    modifiers: final_mods,
                    vk,
                    display,
                });
                return 1;
            }

            if st.enabled {
                let now = now_ms();
                let mod_bit = vk_to_modifier_bit(vk);
                if mod_bit != 0 {
                    if now.saturating_sub(st.last_mod_tap_ms) > 1500 {
                        st.recent_seq_mods = 0;
                    }
                    st.recent_seq_mods |= read_live_modifiers() | mod_bit;
                    st.last_mod_tap_ms = now;
                    return CallNextHookEx(std::ptr::null_mut(), ncode, wparam, lparam);
                }

                let live_mods = read_live_modifiers();
                let seq_mods = if now.saturating_sub(st.last_mod_tap_ms) <= 1500 {
                    st.recent_seq_mods
                } else {
                    0
                };

                if let Some(action) = find_matching_action(&st.config, vk, live_mods, seq_mods) {
                    let is_toggle_action =
                        matches!(action, HotkeyAction::MicMute | HotkeyAction::OutputMute);
                    let already_held = st.held.contains(&vk);
                    if !already_held {
                        st.held.push(vk);
                    }
                    if is_toggle_action && already_held {
                        return CallNextHookEx(std::ptr::null_mut(), ncode, wparam, lparam);
                    }
                    st.recent_seq_mods = 0;
                    drop(st);
                    send(AppEvent::Hotkey(action));
                } else {
                    st.recent_seq_mods = 0;
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), ncode, wparam, lparam)
}

pub fn start(enabled: bool, config: HotkeyBindingsConfig, event_tx: Sender<AppEvent>) {
    let _ = EVENT_TX.set(Mutex::new(event_tx));
    {
        let mut st = state().lock().unwrap();
        st.enabled = enabled;
        st.config = config;
    }

    let handle_slot = HOOK_HANDLE.get_or_init(|| Mutex::new(0));
    std::thread::Builder::new()
        .name("keyboard-hook".into())
        .spawn(move || unsafe {
            let hmod = GetModuleHandleW(std::ptr::null());
            let mut hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_callback), hmod, 0);
            if hook.is_null() {
                hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_callback), std::ptr::null_mut(), 0);
            }
            if let Ok(mut g) = handle_slot.lock() {
                *g = hook as isize;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !hook.is_null() {
                UnhookWindowsHookEx(hook);
            }
        })
        .ok();
}

pub fn update_bindings(enabled: bool, config: HotkeyBindingsConfig) {
    if let Ok(mut st) = state().lock() {
        st.enabled = enabled;
        st.config = config;
        st.held.clear();
        st.recent_seq_mods = 0;
    }
}

pub fn begin_recording() {
    if let Ok(mut st) = state().lock() {
        st.recording = true;
        st.rec_mods = 0;
        st.held.clear();
    }
}

pub fn cancel_recording() {
    if let Ok(mut st) = state().lock() {
        st.recording = false;
        st.rec_mods = 0;
    }
}

pub fn clear_binding(cfg: &mut HotkeyBindingsConfig, action: HotkeyAction) {
    crate::model::set_binding(
        cfg,
        action,
        HotkeyBinding {
            modifiers: 0,
            virtual_key: 0,
            display_text: "Atanmadı".into(),
        },
    );
}
