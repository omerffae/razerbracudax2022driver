use std::fs;
use std::path::Path;

/// Removes leftovers of the old C#/.NET version from the application folder.
/// Called on every startup so existing users are migrated cleanly after the Rust update.
pub fn cleanup_legacy_files() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };

    let legacy_files = [
        "RazerBarracudaXDriver.dll",
        "RazerBarracudaXDriver.deps.json",
        "RazerBarracudaXDriver.runtimeconfig.json",
        "RazerBarracudaXDriver.csproj",
        "RazerBarracudaXDriver.sln",
        "App.xaml",
        "App.xaml.cs",
        "MainWindow.xaml",
        "MainWindow.xaml.cs",
        "build.ps1",
        "app.manifest",
        "build",
    ];
    for name in legacy_files {
        let p = dir.join(name);
        if p.is_file() {
            let _ = fs::remove_file(&p);
        }
    }

    // Remove old source folders only when they still contain the old C# project files.
    let legacydirs = [
        ("Services", "Hid/BarracudaProtocol.cs"),
        ("Models", "AppModels.cs"),
        ("Themes", "RazerDarkTheme.xaml"),
    ];
    for (folder, marker) in legacydirs {
        let folder_path = dir.join(folder);
        if folder_path.join(marker).is_file() || folder_path.join(marker.replace('/', std::path::MAIN_SEPARATOR_STR)).is_file() {
            let _ = fs::remove_dir_all(&folder_path);
        }
    }

    // Any stray C#/XAML files directly next to the exe are legacy too.
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    let lower = ext.to_lowercase();
                    if lower == "cs" || lower == "xaml" {
                        let _ = fs::remove_file(path);
                    }
                }
            }
        }
    }
}

pub fn app_dir() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| Path::new(".").to_path_buf())
}
