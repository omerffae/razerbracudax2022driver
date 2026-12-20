use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use crate::events::UpdateResult;

pub const REPO_OWNER: &str = "omerffae";
pub const REPO_NAME: &str = "razerbracudax2022driver";
pub const REPO_URL: &str = "https://github.com/omerffae/razerbracudax2022driver";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let clean = clean.split('-').next().unwrap_or(clean);
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn with_native_tls(builder: ureq::AgentBuilder) -> ureq::AgentBuilder {
    match ureq::native_tls::TlsConnector::new() {
        Ok(connector) => builder.tls_connector(std::sync::Arc::new(connector)),
        Err(_) => builder,
    }
}

fn http_agent(timeout_secs: u64) -> ureq::Agent {
    with_native_tls(
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(timeout_secs))
            .user_agent(&format!("RazerBarracudaXDriver/{}", CURRENT_VERSION)),
    )
    .build()
}

fn http_agent_no_redirect() -> ureq::Agent {
    with_native_tls(
        ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(10))
            .user_agent(&format!("RazerBarracudaXDriver/{}", CURRENT_VERSION)),
    )
    .build()
}

fn response_from_result(res: Result<ureq::Response, ureq::Error>) -> Option<ureq::Response> {
    match res {
        Ok(r) => Some(r),
        Err(ureq::Error::Status(_, r)) => Some(r),
        Err(_) => None,
    }
}

pub fn check_for_updates() -> UpdateResult {
    let current = CURRENT_VERSION.to_string();
    let mut result = UpdateResult {
        available: false,
        current: current.clone(),
        latest: current.clone(),
        summary: format!("Güncel sürüm kullanıyorsunuz (v{}).", current),
        source: String::new(),
        error: None,
        download_url: None,
        fallback_ref: None,
    };

    // 1. GitHub Releases/latest redirect (no API rate limit)
    let agent = http_agent_no_redirect();
    let latest_url = format!("{}/releases/latest", REPO_URL);
    if let Some(resp) = response_from_result(agent.get(&latest_url).call()) {
        let status = resp.status();
        if (300..400).contains(&status) {
            if let Some(loc) = resp.header("location") {
                if let Some(idx) = loc.find("/releases/tag/") {
                    let tag = loc[idx + "/releases/tag/".len()..].trim_matches('/').to_string();
                    if let Some(v) = parse_semver(&tag) {
                        let latest = format!("{}.{}.{}", v.0, v.1, v.2);
                        if is_newer(&latest, &current) {
                            result.available = true;
                            result.latest = latest;
                            result.source = format!("GitHub Release ({})", tag);
                            result.summary = format!("Yeni GitHub sürümü yayınlandı: {}", tag);
                            result.download_url = Some(format!(
                                "{}/releases/download/{}/RazerBarracudaXDriver.exe",
                                REPO_URL,
                                url_encode(&tag)
                            ));
                            return result;
                        }
                    }
                }
            }
        }
    }

    // 2. Raw version.json fallback from main branch
    let cb = chrono::Utc::now().timestamp_millis();
    let ver_url = format!(
        "https://raw.githubusercontent.com/{}/{}/refs/heads/main/version.json?cb={}",
        REPO_OWNER, REPO_NAME, cb
    );
    let agent = http_agent(12);
    match agent.get(&ver_url).call() {
        Ok(resp) => {
            let mut body = String::new();
            if resp.into_reader().take(65536).read_to_string(&mut body).is_ok() {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                    let remote = json.get("version").and_then(|v| v.as_str()).unwrap_or("");
                    let notes = json.get("notes").and_then(|v| v.as_str()).unwrap_or("");
                    if let Some(v) = parse_semver(remote) {
                        let latest = format!("{}.{}.{}", v.0, v.1, v.2);
                        result.latest = latest.clone();
                        if is_newer(&latest, &current) {
                            result.available = true;
                            result.source = "GitHub (main)".into();
                            result.summary = if notes.trim().is_empty() {
                                format!("GitHub (main) üzerinde yeni sürüm mevcut: v{}", latest)
                            } else {
                                notes.to_string()
                            };
                            result.fallback_ref = Some("refs/heads/main".into());
                            result.download_url = Some(format!(
                                "https://raw.githubusercontent.com/{}/{}/refs/heads/main/RazerBarracudaXDriver.exe?cb={}",
                                REPO_OWNER, REPO_NAME, cb
                            ));
                        }
                    }
                }
            }
        }
        Err(e) => {
            if result.error.is_none() {
                result.error = Some(format!("Güncelleme kontrol edilemedi: {}", e));
            }
        }
    }
    result
}

fn url_encode(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
                c.to_string()
            } else {
                format!("%{:02X}", c as u32)
            }
        })
        .collect()
}

fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

fn download_file(agent: &ureq::Agent, url: &str, dest: &PathBuf, progress: &mut dyn FnMut(i32, String)) -> Result<u64, String> {
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("İndirme hatası: {}", e))?;
    let total = resp
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = resp.into_reader();
    let mut file = fs::File::create(dest).map_err(|e| format!("Dosya oluşturulamadı: {}", e))?;
    let mut buf = [0u8; 32768];
    let mut read_total: u64 = 0;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Okuma hatası: {}", e))?;
        if n == 0 {
            break;
        }
        use std::io::Write;
        file.write_all(&buf[..n]).map_err(|e| format!("Yazma hatası: {}", e))?;
        read_total += n as u64;
        if total > 0 {
            let pct = ((read_total as f64 / total as f64) * 95.0).min(95.0) as i32;
            progress(pct, format!("İndiriliyor... %{}", pct));
        }
    }
    Ok(read_total)
}

pub fn download_and_stage_update(
    update: &UpdateResult,
    progress: &mut dyn FnMut(i32, String),
) -> Result<String, String> {
    let url = update
        .download_url
        .clone()
        .ok_or_else(|| "İndirilecek güncelleme adresi bulunamadı.".to_string())?;

    let batch_id = format!("{:08x}", (chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) as u64) & 0xFFFF_FFFF);
    let staging_dir = std::env::temp_dir().join(format!("RazerBarracudaXDriver_Update_{}", batch_id));
    fs::create_dir_all(&staging_dir).map_err(|e| e.to_string())?;

    let agent = http_agent(60);
    let is_release_asset = url.contains("/releases/download/");
    let exe_dest = staging_dir.join("RazerBarracudaXDriver.exe");
    progress(5, "Güncelleme indiriliyor...".into());
    download_file(&agent, &url, &exe_dest, progress)?;

    if !is_release_asset {
        let ver_url = format!(
            "https://raw.githubusercontent.com/{}/{}/refs/heads/main/version.json",
            REPO_OWNER, REPO_NAME
        );
        let _ = download_file(&agent, &ver_url, &staging_dir.join("version.json"), &mut |_, _| {});
    }

    let meta = fs::metadata(&exe_dest).map_err(|e| e.to_string())?;
    if meta.len() < 40_000 {
        return Err("İndirilen .exe dosyası geçersiz veya bozuk.".into());
    }
    let mut header = [0u8; 2];
    {
        use std::io::Read as _;
        let mut f = fs::File::open(&exe_dest).map_err(|e| e.to_string())?;
        f.read_exact(&mut header).map_err(|e| e.to_string())?;
    }
    if header != *b"MZ" {
        return Err("İndirilen .exe dosyası geçersiz veya bozuk.".into());
    }

    progress(98, "Güncelleme uygulanıyor, uygulama yeniden başlatılacak...".into());

    let app_dir = crate::cleanup::app_dir();
    let current_pid = std::process::id();
    let script_path = std::env::temp_dir().join(format!("rbx_apply_update_{}.ps1", batch_id));
    let log_dir = crate::storage::data_dir();
    let log_path = log_dir.join("updater.log");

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
    ];
    let legacy_ps = legacy_files
        .iter()
        .map(|f| format!("'{}'", ps_escape(f)))
        .collect::<Vec<_>>()
        .join(", ");

    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$targetPid = {pid}
$src = '{src}'
$dst = '{dst}'
$log = '{log}'

function Write-Log([string]$msg) {{
    try {{ Add-Content -LiteralPath $log -Value ("[" + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + "] " + $msg) -Encoding UTF8 }} catch {{}}
}}

Write-Log "Guncelleme basladi. PID=$targetPid SRC=$src DST=$dst"

for ($i = 0; $i -lt 40; $i++) {{
    if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 250
}}
if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {{
    Write-Log "Eski surec hala acik, sonlandiriliyor..."
    Stop-Process -Id $targetPid -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
}}
Start-Sleep -Milliseconds 400

$files = Get-ChildItem -LiteralPath $src -File
foreach ($f in $files) {{
    $destFile = Join-Path $dst $f.Name
    $copied = $false
    for ($attempt = 1; $attempt -le 20; $attempt++) {{
        try {{
            [System.IO.File]::Copy($f.FullName, $destFile, $true)
            $copied = $true
            break
        }} catch {{
            Write-Log "Kopyalama deneme $attempt basarisiz ($($f.Name)): $($_.Exception.Message)"
            Start-Sleep -Milliseconds 350
        }}
    }}
    if (-not $copied) {{ Write-Log "HATA: $($f.Name) kopyalanamadi!" }} else {{ Write-Log "Kopyalandi: $($f.Name)" }}
}}

# Eski C#/.NET dosyalarini temizle
foreach ($legacy in @({legacy})) {{
    $p = Join-Path $dst $legacy
    if (Test-Path -LiteralPath $p) {{ try {{ Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue; Write-Log "Eski dosya silindi: $legacy" }} catch {{}} }}
}}
foreach ($folder in @('Services', 'Models', 'Themes')) {{
    $p = Join-Path $dst $folder
    if (Test-Path -LiteralPath $p) {{ try {{ Remove-Item -LiteralPath $p -Recurse -Force -ErrorAction SilentlyContinue; Write-Log "Eski klasor silindi: $folder" }} catch {{}} }}
}}
Get-ChildItem -LiteralPath $dst -File -Include *.cs, *.xaml -ErrorAction SilentlyContinue | ForEach-Object {{
    try {{ Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }} catch {{}}
}}

$exePath = Join-Path $dst 'RazerBarracudaXDriver.exe'
Start-Sleep -Milliseconds 250
if (Test-Path -LiteralPath $exePath) {{
    $launched = Start-Process -FilePath $exePath -WorkingDirectory $dst -PassThru
    Write-Log "Uygulama yeniden baslatildi. Yeni PID=$($launched.Id)"
}} else {{
    Write-Log "HATA: $exePath bulunamadi!"
}}

try {{ Remove-Item -LiteralPath $src -Recurse -Force -ErrorAction SilentlyContinue }} catch {{}}
try {{ Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue }} catch {{}}
"#,
        pid = current_pid,
        src = ps_escape(&staging_dir.to_string_lossy()),
        dst = ps_escape(&app_dir.to_string_lossy()),
        log = ps_escape(&log_path.to_string_lossy()),
        legacy = legacy_ps,
    );

    // UTF-8 BOM so Windows PowerShell 5.1 reads Turkish (non-ASCII) paths correctly.
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    fs::write(&script_path, bytes).map_err(|e| e.to_string())?;

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path)
        .spawn()
        .map_err(|e| format!("Güncelleme başlatılamadı: {}", e))?;

    Ok("Güncelleme indirildi, uygulama yeniden başlatılıyor...".into())
}
