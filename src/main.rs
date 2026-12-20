#![windows_subsystem = "windows"]

mod audio;
mod cleanup;
mod events;
mod headset;
mod hid;
mod hotkeys;
mod model;
mod protocol;
mod startup;
mod storage;
mod tray;
mod ui;
mod updater;

use std::io::Write;

use events::AppEvent;
use model::{ConnectionStatus, HeadsetState};

fn attach_console() {
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

fn console_println(msg: &str) {
    let line = format!("{}\r\n", msg);
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, WriteFile, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use windows_sys::Win32::System::Console::STD_OUTPUT_HANDLE;
        use windows_sys::Win32::System::Console::GetStdHandle;

        let mut handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut created = false;
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            let name: Vec<u16> = "CONOUT$".encode_utf16().chain(std::iter::once(0)).collect();
            handle = CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            created = true;
        }
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            let mut written: u32 = 0;
            WriteFile(handle, line.as_ptr() as *const _, line.len() as u32, &mut written, std::ptr::null_mut());
            if created {
                CloseHandle(handle);
            }
        }
    }
    let _ = std::io::stdout().flush();
}

fn write_app_file(name: &str, content: &str) {
    let path = cleanup::app_dir().join(name);
    let _ = std::fs::write(path, content);
}

fn run_probe() -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "=== Razer Barracuda X (2022) Donanim Tanilama ===");
    let interfaces = protocol::find_control_interfaces();
    let _ = writeln!(out, "HID Arayuz Sayisi: {}", interfaces.len());
    for inf in &interfaces {
        let _ = writeln!(out, "  - {} ({})", inf, inf.product_name);
    }

    let (snap, status, dongle) = protocol::read_full_snapshot();
    if let Some(s) = snap {
        let _ = writeln!(
            out,
            "Durum: BAGLI ({})",
            if s.is_charging { "Sarj Oluyor" } else { "Pilde" }
        );
        let _ = writeln!(out, "Alici: {}", s.dongle_description);
        let _ = writeln!(
            out,
            "Pil: %{} ({} mV)",
            s.battery_percent,
            s.millivolts.map(|v| v.to_string()).unwrap_or_else(|| "--".into())
        );
        let _ = writeln!(out, "Firmware: {}", s.firmware_version);
        let _ = writeln!(out, "EQ Preset: 0x{:02X}", s.eq_preset);
        let _ = writeln!(
            out,
            "Ozel EQ (0..10): {:?}",
            s.custom_eq_bands
        );
        let _ = writeln!(
            out,
            "Otomatik Kapanma: {}",
            if s.standby_minutes == 0 {
                "Kapali".to_string()
            } else {
                format!("{} dk", s.standby_minutes)
            }
        );
        let _ = writeln!(
            out,
            "Oyun Modu: {} | DND: {}",
            if s.gaming_mode { "Acik" } else { "Kapali" },
            if s.do_not_disturb { "Acik" } else { "Kapali" }
        );
    } else {
        let _ = writeln!(
            out,
            "Durum: {:?} | Alici: {}",
            status,
            dongle.map(|d| d.to_string()).unwrap_or_else(|| "Yok".into())
        );
    }

    let audio_snap = audio::probe_snapshot();
    let _ = writeln!(
        out,
        "Cikis Sesi: {} | %{} | Mute={} | Barracuda={}",
        audio_snap.output_device_name,
        audio_snap.output_volume_percent,
        audio_snap.output_muted,
        audio_snap.is_barracuda_output
    );
    let _ = writeln!(
        out,
        "Mikrofon: {} | %{} | Mute={} | Barracuda={}",
        audio_snap.input_device_name,
        audio_snap.input_volume_percent,
        audio_snap.input_muted,
        audio_snap.is_barracuda_input
    );
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).map(|a| a.to_lowercase()).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    if has("--selftest") {
        attach_console();
        match protocol::run_self_test() {
            Ok(()) => {
                console_println("SELFTEST_OK");
                std::process::exit(0);
            }
            Err(e) => {
                console_println(&format!("SELFTEST_FAIL: {}", e));
                std::process::exit(1);
            }
        }
    }

    if has("--probe") {
        attach_console();
        let out = run_probe();
        console_println(out.trim_end());
        write_app_file("probe_result.txt", &out);
        std::process::exit(0);
    }

    if has("--check-update") {
        attach_console();
        let res = updater::check_for_updates();
        let msg = format!(
            "CURRENT={} LATEST={} AVAILABLE={} SRC={} ERR={}",
            res.current,
            res.latest,
            res.available,
            res.source,
            res.error.clone().unwrap_or_default()
        );
        console_println(&msg);
        write_app_file("update_check.txt", &msg);
        std::process::exit(0);
    }

    if has("--apply-update") {
        attach_console();
        let res = updater::check_for_updates();
        if res.available {
            let mut noop = |_p: i32, _s: String| {};
            match updater::download_and_stage_update(&res, &mut noop) {
                Ok(msg) => {
                    console_println(&format!("APPLY_OK=true MSG={}", msg));
                    std::process::exit(0);
                }
                Err(e) => {
                    console_println(&format!("APPLY_OK=false MSG={}", e));
                    std::process::exit(1);
                }
            }
        } else {
            console_println(&format!(
                "APPLY_SKIPPED CURRENT={} LATEST={}",
                res.current, res.latest
            ));
            std::process::exit(0);
        }
    }

    let start_minimized = has("--minimized");

    if !startup::acquire_single_instance() {
        std::process::exit(0);
    }

    cleanup::cleanup_legacy_files();

    let (tx, rx) = std::sync::mpsc::channel::<AppEvent>();

    tray::spawn(tx.clone());
    startup::spawn_show_signal_listener(|| tray::show_window());

    let settings = storage::load_settings();
    hotkeys::start(settings.global_hotkeys_enabled, settings.hotkeys.clone(), tx.clone());
    let headset_tx = headset::spawn(tx.clone(), settings.poll_interval_seconds);
    let audio_tx = audio::spawn(tx.clone());

    ui::run(ui::UiChannels {
        start_minimized,
        events: rx,
        event_tx: tx,
        headset_tx: headset_tx.clone(),
        audio_tx: audio_tx.clone(),
    });

    let _ = headset_tx.send(headset::HeadsetCmd::Shutdown);
    let _ = audio_tx.send(audio::AudioCmd::Shutdown);
    let _ = ConnectionStatus::Connected;
    let _: HeadsetState = HeadsetState::default();
}
