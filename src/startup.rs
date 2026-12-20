use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, OpenEventW, SetEvent};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_REG_NAME: &str = "RazerBarracudaXDriver";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_auto_start_enabled() -> bool {
    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let path = wide(RUN_KEY);
        if RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let name = wide(APP_REG_NAME);
        let mut ty: u32 = 0;
        let mut size: u32 = 0;
        let res = RegQueryValueExW(key, name.as_ptr(), std::ptr::null(), &mut ty, std::ptr::null_mut(), &mut size);
        RegCloseKey(key);
        res == ERROR_SUCCESS && size > 2
    }
}

pub fn set_auto_start(enable: bool) -> bool {
    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let path = wide(RUN_KEY);
        if RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_SET_VALUE, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let name = wide(APP_REG_NAME);
        let ok = if enable {
            let exe = match std::env::current_exe() {
                Ok(p) => p.to_string_lossy().to_string(),
                Err(_) => {
                    RegCloseKey(key);
                    return false;
                }
            };
            let value = wide(&format!("\"{}\" --minimized", exe));
            let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
            RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, bytes.as_ptr(), bytes.len() as u32) == ERROR_SUCCESS
        } else {
            let res = RegDeleteValueW(key, name.as_ptr());
            res == ERROR_SUCCESS
        };
        RegCloseKey(key);
        ok
    }
}

static SINGLE_MUTEX: OnceLock<usize> = OnceLock::new();

/// Returns true when this is the first instance. If another instance exists, signals it to show its window.
pub fn acquire_single_instance() -> bool {
    unsafe {
        let name = wide("Local\\RazerBarracudaXDriver.SingleInstance");
        let handle = CreateMutexW(std::ptr::null(), 1, name.as_ptr());
        if handle.is_null() {
            return true;
        }
        let already = windows_sys::Win32::Foundation::GetLastError() == 183; // ERROR_ALREADY_EXISTS
        if already {
            let ev_name = wide("Local\\RazerBarracudaXDriver.ShowWindow");
            let ev = OpenEventW(0x0002 /* EVENT_MODIFY_STATE */, 0, ev_name.as_ptr());
            if !ev.is_null() {
                SetEvent(ev);
                CloseHandle(ev);
            }
            CloseHandle(handle);
            return false;
        }
        let _ = SINGLE_MUTEX.set(handle as usize);
        true
    }
}

/// Background thread that waits for the "show window" signal from a second instance.
pub fn spawn_show_signal_listener(on_show: impl Fn() + Send + 'static) {
    unsafe {
        let ev_name = wide("Local\\RazerBarracudaXDriver.ShowWindow");
        let ev = CreateEventW(std::ptr::null(), 0, 0, ev_name.as_ptr());
        if ev.is_null() {
            return;
        }
        let addr = ev as usize;
        std::thread::spawn(move || {
            let handle = addr as windows_sys::Win32::Foundation::HANDLE;
            loop {
                let w = windows_sys::Win32::System::Threading::WaitForSingleObject(handle, 0xFFFFFFFF);
                if w == 0 {
                    on_show();
                } else {
                    break;
                }
            }
        });
    }
}
