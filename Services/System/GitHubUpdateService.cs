using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;

namespace RazerBarracudaXDriver.Services.Platform;

public sealed class UpdateDownloadFile
{
    public string FileName { get; init; } = string.Empty;
    public string DownloadUrl { get; init; } = string.Empty;
}

public sealed class UpdateCheckResult
{
    public bool IsUpdateAvailable { get; init; }
    public string CurrentVersion { get; init; } = "1.1.0";
    public string LatestVersion { get; init; } = string.Empty;
    public string Summary { get; init; } = string.Empty;
    public string SourceDescription { get; init; } = string.Empty;
    public List<UpdateDownloadFile> FilesToDownload { get; init; } = [];
    public string? ErrorMessage { get; init; }
}

/// <summary>
/// https://github.com/omerffae/razerbracudax2022driver deposunu GitHub REST API rate-limit'ine (60/saat)
/// takılmadan kontrol eder: hem GitHub Releases yönlendirmesini hem de raw.githubusercontent.com
/// üzerinden main/master branch version.json dosyasını okur ve son sürümü aynı dizine indirip uygular.
/// </summary>
public sealed class GitHubUpdateService : IDisposable
{
    public const string RepoOwner = "omerffae";
    public const string RepoName = "razerbracudax2022driver";
    public const string RepoUrl = $"https://github.com/{RepoOwner}/{RepoName}";

    private static readonly string[] RuntimeFileNames =
    [
        "RazerBarracudaXDriver.exe",
        "RazerBarracudaXDriver.dll",
        "RazerBarracudaXDriver.deps.json",
        "RazerBarracudaXDriver.runtimeconfig.json",
        "version.json"
    ];

    private readonly HttpClient _http;
    private readonly HttpClient _noRedirectHttp;

    public string CurrentVersionString { get; }
    public Version CurrentVersion { get; }

    public GitHubUpdateService()
    {
        Version v = Assembly.GetExecutingAssembly().GetName().Version ?? new Version(1, 1, 0);
        CurrentVersion = new Version(v.Major, v.Minor, Math.Max(0, v.Build));
        CurrentVersionString = $"{CurrentVersion.Major}.{CurrentVersion.Minor}.{CurrentVersion.Build}";

        _http = new HttpClient { Timeout = TimeSpan.FromSeconds(12) };
        _http.DefaultRequestHeaders.UserAgent.ParseAdd($"RazerBarracudaXDriver/{CurrentVersionString}");
        _http.DefaultRequestHeaders.CacheControl = new CacheControlHeaderValue { NoCache = true, NoStore = true };

        _noRedirectHttp = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false })
        {
            Timeout = TimeSpan.FromSeconds(10)
        };
        _noRedirectHttp.DefaultRequestHeaders.UserAgent.ParseAdd($"RazerBarracudaXDriver/{CurrentVersionString}");
        _noRedirectHttp.DefaultRequestHeaders.CacheControl = new CacheControlHeaderValue { NoCache = true, NoStore = true };
    }

    public async Task<UpdateCheckResult> CheckForUpdatesAsync(CancellationToken ct = default)
    {
        try
        {
            // 1. Önce GitHub Releases/latest HTTP 302 yönlendirmesini kontrol et (API rate-limit'i YOKTUR)
            UpdateCheckResult? releaseResult = await TryCheckLatestReleaseRedirectAsync(ct).ConfigureAwait(false);
            if (releaseResult != null && releaseResult.IsUpdateAvailable)
                return releaseResult;

            // 2. Git Smart HTTP (info/refs) ile anlık (0 ms önbelleksiz, rate-limit'siz) son commit SHA'yı al
            (string? commitSha, string? branchName) = await TryResolveHeadCommitShaAsync(ct).ConfigureAwait(false);
            if (!string.IsNullOrEmpty(commitSha))
            {
                UpdateCheckResult? shaResult = await TryCheckRawRefAsync(commitSha, $"GitHub ({branchName ?? "main"} @ {commitSha[..7]})", ct).ConfigureAwait(false);
                if (shaResult != null)
                    return shaResult;
            }

            // 3. Yedek: doğrudan refs/heads/main veya master üzerinden oku
            UpdateCheckResult? branchResult = await TryCheckRawRefAsync("refs/heads/main", "GitHub (main)", ct).ConfigureAwait(false)
                ?? await TryCheckRawRefAsync("refs/heads/master", "GitHub (master)", ct).ConfigureAwait(false);

            if (branchResult != null)
                return branchResult;

            return new UpdateCheckResult
            {
                IsUpdateAvailable = false,
                CurrentVersion = CurrentVersionString,
                LatestVersion = CurrentVersionString,
                Summary = $"Güncel sürüm kullanıyorsunuz (v{CurrentVersionString})."
            };
        }
        catch (Exception ex)
        {
            return new UpdateCheckResult
            {
                IsUpdateAvailable = false,
                CurrentVersion = CurrentVersionString,
                ErrorMessage = $"Güncelleme kontrol edilemedi: {ex.Message}"
            };
        }
    }

    private async Task<UpdateCheckResult?> TryCheckLatestReleaseRedirectAsync(CancellationToken ct)
    {
        try
        {
            using var req = new HttpRequestMessage(HttpMethod.Head, $"{RepoUrl}/releases/latest");
            using HttpResponseMessage resp = await _noRedirectHttp.SendAsync(req, ct).ConfigureAwait(false);
            if (resp.StatusCode is not (HttpStatusCode.Found or HttpStatusCode.MovedPermanently or HttpStatusCode.TemporaryRedirect))
                return null;

            string? location = resp.Headers.Location?.ToString();
            if (string.IsNullOrEmpty(location)) return null;

            const string marker = "/releases/tag/";
            int idx = location.IndexOf(marker, StringComparison.OrdinalIgnoreCase);
            if (idx < 0) return null;

            string tag = location[(idx + marker.Length)..].Trim('/');
            if (!TryParseSemVer(tag, out Version? remoteVer) || remoteVer == null || remoteVer <= CurrentVersion)
                return null;

            // Release altında tek dosya RazerBarracudaXDriver.exe eki var mı kontrol et
            string assetUrl = $"{RepoUrl}/releases/download/{Uri.EscapeDataString(tag)}/RazerBarracudaXDriver.exe";
            using var assetCheck = new HttpRequestMessage(HttpMethod.Head, assetUrl);
            using HttpResponseMessage assetResp = await _noRedirectHttp.SendAsync(assetCheck, ct).ConfigureAwait(false);
            bool hasExeAsset = assetResp.IsSuccessStatusCode ||
                               assetResp.StatusCode is HttpStatusCode.Found or HttpStatusCode.TemporaryRedirect;

            List<UpdateDownloadFile> files;
            string sourceDesc;
            if (hasExeAsset)
            {
                files = [new UpdateDownloadFile { FileName = "RazerBarracudaXDriver.exe", DownloadUrl = assetUrl }];
                sourceDesc = $"GitHub Release ({tag})";
            }
            else
            {
                (string? sha, _) = await TryResolveHeadCommitShaAsync(ct).ConfigureAwait(false);
                files = BuildRawRefDownloadList(string.IsNullOrEmpty(sha) ? "refs/heads/main" : sha);
                sourceDesc = $"GitHub Release ({tag}) / main";
            }

            return new UpdateCheckResult
            {
                IsUpdateAvailable = true,
                CurrentVersion = CurrentVersionString,
                LatestVersion = $"{remoteVer.Major}.{remoteVer.Minor}.{remoteVer.Build}",
                Summary = $"Yeni GitHub sürümü yayınlandı: {tag}",
                SourceDescription = sourceDesc,
                FilesToDownload = files
            };
        }
        catch
        {
            return null;
        }
    }

    private async Task<(string? CommitSha, string? Branch)> TryResolveHeadCommitShaAsync(CancellationToken ct)
    {
        try
        {
            long cb = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            string url = $"{RepoUrl}.git/info/refs?service=git-upload-pack&cb={cb}";
            using HttpResponseMessage resp = await _http.GetAsync(url, ct).ConfigureAwait(false);
            if (!resp.IsSuccessStatusCode) return (null, null);

            string body = await resp.Content.ReadAsStringAsync(ct).ConfigureAwait(false);
            Match m = Regex.Match(body, @"([0-9a-f]{40})\s+refs/heads/(main|master)\b", RegexOptions.IgnoreCase);
            if (m.Success)
                return (m.Groups[1].Value, m.Groups[2].Value);
        }
        catch { }
        return (null, null);
    }

    private async Task<UpdateCheckResult?> TryCheckRawRefAsync(string gitRef, string sourceDesc, CancellationToken ct)
    {
        long cb = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        string verUrl = $"https://raw.githubusercontent.com/{RepoOwner}/{RepoName}/{gitRef}/version.json?cb={cb}";

        using HttpResponseMessage resp = await _http.GetAsync(verUrl, ct).ConfigureAwait(false);
        if (!resp.IsSuccessStatusCode) return null;

        string json = await resp.Content.ReadAsStringAsync(ct).ConfigureAwait(false);
        using JsonDocument doc = JsonDocument.Parse(json);

        string? verRaw = doc.RootElement.TryGetProperty("version", out var vEl) ? vEl.GetString() : null;
        string notes = doc.RootElement.TryGetProperty("notes", out var nEl) ? (nEl.GetString() ?? "") : "";

        if (!TryParseSemVer(verRaw, out Version? remoteVer) || remoteVer == null)
            return null;

        string latestStr = $"{remoteVer.Major}.{remoteVer.Minor}.{remoteVer.Build}";
        if (remoteVer <= CurrentVersion)
        {
            return new UpdateCheckResult
            {
                IsUpdateAvailable = false,
                CurrentVersion = CurrentVersionString,
                LatestVersion = latestStr,
                Summary = $"Güncel sürüm kullanıyorsunuz (v{CurrentVersionString})."
            };
        }

        return new UpdateCheckResult
        {
            IsUpdateAvailable = true,
            CurrentVersion = CurrentVersionString,
            LatestVersion = latestStr,
            Summary = string.IsNullOrWhiteSpace(notes)
                ? $"{sourceDesc} üzerinde yeni sürüm mevcut: v{latestStr}"
                : notes,
            SourceDescription = sourceDesc,
            FilesToDownload = BuildRawRefDownloadList(gitRef)
        };
    }

    private static List<UpdateDownloadFile> BuildRawRefDownloadList(string gitRef)
    {
        long cb = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        var list = new List<UpdateDownloadFile>(RuntimeFileNames.Length);
        foreach (string fname in RuntimeFileNames)
        {
            list.Add(new UpdateDownloadFile
            {
                FileName = fname,
                DownloadUrl = $"https://raw.githubusercontent.com/{RepoOwner}/{RepoName}/{gitRef}/{fname}?cb={cb}"
            });
        }
        return list;
    }

    /// <summary>
    /// Yeni sürüm dosyalarını geçici dizine indirir, PE (.exe) başlığını doğrular ve
    /// mevcut uygulama dizinine kopyalayıp uygulamayı otomatik yeniden başlatır.
    /// </summary>
    public async Task<(bool ReadyToRestart, string Message)> DownloadAndStageUpdateAsync(
        UpdateCheckResult update,
        IProgress<(int Percent, string Status)>? progress = null,
        CancellationToken ct = default)
    {
        if (!update.IsUpdateAvailable || update.FilesToDownload.Count == 0)
            return (false, "İndirilecek güncelleme dosyası bulunamadı.");

        string batchId = Guid.NewGuid().ToString("N")[..8];
        string stagingDir = Path.Combine(Path.GetTempPath(), $"RazerBarracudaXDriver_Update_{batchId}");
        Directory.CreateDirectory(stagingDir);

        try
        {
            int totalFiles = update.FilesToDownload.Count;
            for (int i = 0; i < totalFiles; i++)
            {
                var file = update.FilesToDownload[i];
                string destPath = Path.Combine(stagingDir, file.FileName);
                progress?.Report((i * 100 / totalFiles, $"İndiriliyor ({i + 1}/{totalFiles}): {file.FileName}"));

                using HttpResponseMessage resp = await _http.GetAsync(file.DownloadUrl, HttpCompletionOption.ResponseHeadersRead, ct).ConfigureAwait(false);
                if (!resp.IsSuccessStatusCode)
                {
                    // version.json opsiyonel olabilir, ancak .exe / .dll zorunlu
                    if (file.FileName.Equals("version.json", StringComparison.OrdinalIgnoreCase))
                        continue;
                    resp.EnsureSuccessStatusCode();
                }

                long? totalBytes = resp.Content.Headers.ContentLength;
                await using Stream src = await resp.Content.ReadAsStreamAsync(ct).ConfigureAwait(false);
                await using FileStream dst = File.Create(destPath);

                var buf = new byte[32768];
                long readTotal = 0;
                int n;
                while ((n = await src.ReadAsync(buf, ct).ConfigureAwait(false)) > 0)
                {
                    await dst.WriteAsync(buf.AsMemory(0, n), ct).ConfigureAwait(false);
                    readTotal += n;
                    if (totalBytes is > 0)
                    {
                        double fileFrac = (double)readTotal / totalBytes.Value;
                        int pct = (int)Math.Clamp(((i + fileFrac) / totalFiles) * 100.0, 0, 99);
                        progress?.Report((pct, $"İndiriliyor: {file.FileName} (%{pct})"));
                    }
                }
            }

            string stagedExe = Path.Combine(stagingDir, "RazerBarracudaXDriver.exe");
            if (!File.Exists(stagedExe))
                return (false, "İndirilen pakette RazerBarracudaXDriver.exe bulunamadı.");

            byte[] header = new byte[2];
            using (var fs = File.OpenRead(stagedExe))
            {
                if (fs.Length < 40_000 || fs.Read(header, 0, 2) < 2 || header[0] != 0x4D || header[1] != 0x5A)
                    return (false, "İndirilen .exe dosyası geçersiz veya bozuk.");
            }

            progress?.Report((100, "Güncelleme uygulanıyor, uygulama yeniden başlatılacak..."));

            string appDir = AppContext.BaseDirectory.TrimEnd('\\', '/');
            int currentPid = Environment.ProcessId;
            string scriptPath = Path.Combine(Path.GetTempPath(), $"rbx_apply_update_{batchId}.ps1");
            string logDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "RazerBarracudaXDriver");
            Directory.CreateDirectory(logDir);
            string logPath = Path.Combine(logDir, "updater.log");

            static string PsEscape(string s) => s.Replace("'", "''");

            string psScript = $$"""
                $ErrorActionPreference = 'Stop'
                $targetPid = {{currentPid}}
                $src = '{{PsEscape(stagingDir)}}'
                $dst = '{{PsEscape(appDir)}}'
                $log = '{{PsEscape(logPath)}}'

                function Write-Log([string]$msg) {
                    try { Add-Content -LiteralPath $log -Value ("[" + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + "] " + $msg) -Encoding UTF8 } catch {}
                }

                Write-Log "Guncelleme basladi. PID=$targetPid SRC=$src DST=$dst"

                # 1. Mevcut uygulama tamamen kapanana kadar bekle (en fazla 10 sn)
                for ($i = 0; $i -lt 40; $i++) {
                    if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) { break }
                    Start-Sleep -Milliseconds 250
                }
                if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {
                    Write-Log "Eski surec hala acik, sonlandiriliyor..."
                    Stop-Process -Id $targetPid -Force -ErrorAction SilentlyContinue
                    Start-Sleep -Milliseconds 500
                }

                # Dosya kilitlerinin serbest kalmasi icin kisa bekleme
                Start-Sleep -Milliseconds 400

                # 2. Tum indirilen dosyalari yeniden denemeli olarak hedef dizine kopyala (Unicode/OneDrive guvenli)
                $files = Get-ChildItem -LiteralPath $src -File
                foreach ($f in $files) {
                    $destFile = Join-Path $dst $f.Name
                    $copied = $false
                    for ($attempt = 1; $attempt -le 20; $attempt++) {
                        try {
                            [System.IO.File]::Copy($f.FullName, $destFile, $true)
                            $copied = $true
                            break
                        } catch {
                            Write-Log "Kopyalama deneme $attempt basarisiz ($($f.Name)): $($_.Exception.Message)"
                            Start-Sleep -Milliseconds 350
                        }
                    }
                    if (-not $copied) {
                        Write-Log "HATA: $($f.Name) kopyalanamadi!"
                    } else {
                        Write-Log "Kopyalandi: $($f.Name)"
                    }
                }

                $exePath = Join-Path $dst 'RazerBarracudaXDriver.exe'
                $dllPath = Join-Path $dst 'RazerBarracudaXDriver.dll'
                if (Test-Path -LiteralPath $dllPath) {
                    $ver = (Get-Item -LiteralPath $dllPath).VersionInfo.FileVersion
                    Write-Log "Yeni DLL surumu: $ver"
                }

                # 3. Guncellenmis uygulamayi ayni dizinden otomatik baslat
                Start-Sleep -Milliseconds 250
                if (Test-Path -LiteralPath $exePath) {
                    $launched = Start-Process -FilePath $exePath -WorkingDirectory $dst -PassThru
                    Write-Log "Uygulama yeniden baslatildi. Yeni PID=$($launched.Id)"
                } else {
                    Write-Log "HATA: $exePath bulunamadi!"
                }

                # 4. Gecici dosyalari temizle
                try { Remove-Item -LiteralPath $src -Recurse -Force -ErrorAction SilentlyContinue } catch {}
                try { Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue } catch {}
                """;

            // UTF-8 BOM ile yaz -> PowerShell 5.1/7 Turkce (Masaustu vb.) yollarini %100 dogru okur
            File.WriteAllText(scriptPath, psScript, new UTF8Encoding(encoderShouldEmitUTF8Identifier: true));

            Process.Start(new ProcessStartInfo
            {
                FileName = "powershell.exe",
                Arguments = $"-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File \"{scriptPath}\"",
                UseShellExecute = false,
                CreateNoWindow = true,
                WindowStyle = ProcessWindowStyle.Hidden
            });

            return (true, "Güncelleme indirildi, uygulama yeniden başlatılıyor...");
        }
        catch (Exception ex)
        {
            try { Directory.Delete(stagingDir, recursive: true); } catch { }
            return (false, $"Güncelleme indirilemedi: {ex.Message}");
        }
    }

    public static bool TryParseSemVer(string? raw, out Version? version)
    {
        version = null;
        if (string.IsNullOrWhiteSpace(raw)) return false;
        string clean = raw.Trim().TrimStart('v', 'V');
        int dash = clean.IndexOf('-');
        if (dash >= 0) clean = clean[..dash];
        if (!Version.TryParse(clean, out Version? parsed) || parsed == null) return false;
        version = new Version(parsed.Major, Math.Max(0, parsed.Minor), Math.Max(0, parsed.Build));
        return true;
    }

    public void Dispose()
    {
        _http.Dispose();
        _noRedirectHttp.Dispose();
    }
}
