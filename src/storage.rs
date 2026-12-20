use chrono::{DateTime, Local};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use crate::model::{AppSettings, BatteryHistoryEntry, CustomEqProfileWire};

pub fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    let dir = PathBuf::from(base).join("RazerBarracudaXDriver");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}
pub fn eq_profiles_path() -> PathBuf {
    data_dir().join("eq_profiles.json")
}
pub fn history_json_path() -> PathBuf {
    data_dir().join("battery_history.json")
}
pub fn history_csv_path() -> PathBuf {
    data_dir().join("battery_history.csv")
}

pub fn load_settings() -> AppSettings {
    if let Ok(text) = fs::read_to_string(settings_path()) {
        if let Ok(mut s) = serde_json::from_str::<AppSettings>(&text) {
            s.poll_interval_seconds = s.poll_interval_seconds.clamp(5, 300);
            return s;
        }
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) {
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(settings_path(), json);
    }
}

fn default_profiles() -> Vec<CustomEqProfileWire> {
    let now = Local::now();
    vec![
        CustomEqProfileWire {
            name: "FPS Ayak Sesi".into(),
            bands: [3, 4, 4, 5, 6, 7, 8, 8, 7, 6],
            is_built_in: true,
            updated_at: Some(now),
        },
        CustomEqProfileWire {
            name: "Bas Güçlendirme".into(),
            bands: [8, 8, 7, 6, 5, 5, 5, 6, 6, 5],
            is_built_in: true,
            updated_at: Some(now),
        },
        CustomEqProfileWire {
            name: "Harman Dengeli".into(),
            bands: [5, 4, 3, 4, 5, 6, 6, 6, 5, 5],
            is_built_in: true,
            updated_at: Some(now),
        },
        CustomEqProfileWire {
            name: "Vokal & Sohbet".into(),
            bands: [3, 3, 4, 6, 7, 8, 7, 6, 4, 4],
            is_built_in: true,
            updated_at: Some(now),
        },
    ]
}

pub fn load_eq_profiles() -> Vec<CustomEqProfileWire> {
    if let Ok(text) = fs::read_to_string(eq_profiles_path()) {
        if let Ok(list) = serde_json::from_str::<Vec<CustomEqProfileWire>>(&text) {
            if !list.is_empty() {
                return list;
            }
        }
    }
    let defaults = default_profiles();
    save_eq_profiles(&defaults);
    defaults
}

pub fn save_eq_profiles(profiles: &[CustomEqProfileWire]) {
    if let Ok(json) = serde_json::to_string_pretty(profiles) {
        let _ = fs::write(eq_profiles_path(), json);
    }
}

pub fn load_battery_history() -> Vec<BatteryHistoryEntry> {
    if let Ok(text) = fs::read_to_string(history_json_path()) {
        if let Ok(list) = serde_json::from_str::<Vec<BatteryHistoryEntry>>(&text) {
            return list;
        }
    }
    Vec::new()
}

pub fn save_battery_history(list: &[BatteryHistoryEntry]) {
    if let Ok(json) = serde_json::to_string_pretty(list) {
        let _ = fs::write(history_json_path(), json);
    }
}

pub fn append_battery_event(
    list: &mut Vec<BatteryHistoryEntry>,
    battery_percent: i32,
    is_charging: bool,
    event_type: &str,
    millivolts: Option<i32>,
    also_append_csv: bool,
) {
    let entry = BatteryHistoryEntry {
        timestamp: chrono::Utc::now(),
        battery_percent: battery_percent.clamp(0, 100),
        is_charging,
        event_type: event_type.to_string(),
        millivolts,
    };

    if let Some(last) = list.last() {
        let dt = (entry.timestamp - last.timestamp).num_milliseconds() as f64 / 1000.0;
        if last.battery_percent == entry.battery_percent
            && last.is_charging == entry.is_charging
            && last.event_type == entry.event_type
            && dt < 15.0
        {
            return;
        }
    }

    list.push(entry.clone());
    if list.len() > 5000 {
        let excess = list.len() - 5000;
        list.drain(0..excess);
    }

    save_battery_history(list);
    if also_append_csv {
        append_csv_row(&entry);
    }
}

fn format_csv_row(e: &BatteryHistoryEntry) -> String {
    use chrono::{Datelike, Timelike};
    let l = e.timestamp.with_timezone(&Local);
    let local = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        l.year(), l.month(), l.day(), l.hour(), l.minute(), l.second()
    );
    let u = e.timestamp;
    let utc = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}Z",
        u.year(), u.month(), u.day(), u.hour(), u.minute(), u.second(),
        u.timestamp_subsec_nanos() / 100
    );
    let ev = e.event_type.replace('"', "\"\"");
    let mv = e.millivolts.map(|v| v.to_string()).unwrap_or_default();
    format!(
        "{},{},{},{},\"{}\",{}",
        local, utc, e.battery_percent, e.is_charging, ev, mv
    )
}

fn append_csv_row(entry: &BatteryHistoryEntry) {
    let path = history_csv_path();
    let write_header = !path.exists();
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        if write_header {
            let _ = writeln!(
                f,
                "\u{feff}TimestampLocal,TimestampUtc,BatteryPercent,IsCharging,EventType,Millivolts"
            );
        }
        let _ = writeln!(f, "{}", format_csv_row(entry));
    }
}

pub fn export_history_to_csv(destination: &str, entries: &[BatteryHistoryEntry]) -> std::io::Result<()> {
    let mut out = String::new();
    out.push_str("TimestampLocal,TimestampUtc,BatteryPercent,IsCharging,EventType,Millivolts\r\n");
    for e in entries {
        out.push_str(&format_csv_row(e));
        out.push_str("\r\n");
    }
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(out.as_bytes());
    fs::write(destination, bytes)
}

pub fn clear_history() {
    let _ = fs::write(history_json_path(), "[]");
    let csv = history_csv_path();
    if csv.exists() {
        let _ = fs::remove_file(csv);
    }
}

pub fn compute_battery_stats(
    history: &[BatteryHistoryEntry],
    current_percent: Option<i32>,
    is_charging: bool,
) -> (Option<f64>, String, usize) {
    let charge_sessions = history.iter().filter(|h| h.event_type == "Şarj Başladı").count();
    let last_full = history.iter().rev().find(|h| h.battery_percent >= 99);
    let last_full_text = match last_full {
        Some(e) => e
            .timestamp
            .with_timezone(&Local)
            .format("%d.%m %H:%M")
            .to_string(),
        None => "Henüz yok".into(),
    };

    let Some(pct) = current_percent else {
        return (None, last_full_text, charge_sessions);
    };
    if is_charging {
        return (None, last_full_text, charge_sessions);
    }

    let week_ago: DateTime<chrono::Utc> = chrono::Utc::now() - chrono::Duration::days(7);
    let mut recent: Vec<&BatteryHistoryEntry> = history
        .iter()
        .filter(|h| !h.is_charging && h.timestamp >= week_ago)
        .collect();
    recent.sort_by_key(|h| h.timestamp);

    let mut total_hours = 0.0;
    let mut total_drop = 0.0;
    for w in recent.windows(2) {
        let prev = w[0];
        let curr = w[1];
        let dt_hours = (curr.timestamp - prev.timestamp).num_milliseconds() as f64 / 3_600_000.0;
        let drop = prev.battery_percent - curr.battery_percent;
        if dt_hours > 0.05 && dt_hours < 6.0 && drop > 0 && drop <= 40 {
            total_hours += dt_hours;
            total_drop += drop as f64;
        }
    }

    let drain_per_hour = if total_hours >= 0.5 && total_drop >= 3.0 {
        Some(total_drop / total_hours)
    } else {
        None
    };

    let rate = match drain_per_hour {
        Some(r) if r > 0.5 && r < 15.0 => r,
        _ => 2.0,
    };
    let est = (pct as f64 / rate).max(0.0);
    let est = (est * 10.0).round() / 10.0;
    (Some(est), last_full_text, charge_sessions)
}
