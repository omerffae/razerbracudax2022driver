using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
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
/// https://github.com/omerffae/razerbracudax2022driver deposundan hem GitHub Releases hem de
/// main/master branch push'larını kontrol eder ve tek tıkla mevcut uygulama dizinine indirip günceller.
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

    public string CurrentVersionString { get; }
    public Version CurrentVersion { get; }

    public GitHubUpdateService()
    {
        Version v = Assembly.GetExecutingAssembly().GetName().Version ?? new Version(1, 1, 0);
        CurrentVersion = new Version(v.Major, v.Minor, Math.Max(0, v.Build));
        CurrentVersionString = $"{CurrentVersion.Major}.{CurrentVersion.Minor}.{CurrentVersion.Build}";

        // Aynı dizinde version.json varsa ve geçerliyse daha yeni olanı temel al
        string localVerJson = Path.Combine(AppContext.BaseDirectory, "version.json");
        if (File.Exists(localVerJson))
        {
            try
            {
                using JsonDocument doc = JsonDocument.Parse(File.ReadAllText(localVerJson));
                if (doc.RootElement.TryGetProperty("version", out JsonElement verEl) &&
                    TryParseSemVer(verEl.GetString(), out Version? parsed) && parsed != null && parsed > CurrentVersion)
                {
                    CurrentVersion = parsed;
                    CurrentVersionString = $"{parsed.Major}.{parsed.Minor}.{parsed.Build}";
                }
            }
            catch { }
        }

        _http = new HttpClient { Timeout = TimeSpan.FromSeconds(12) };
        _http.DefaultRequestHeaders.UserAgent.ParseAdd($"RazerBarracudaXDriver/{CurrentVersionString}");
        _http.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
    }

    public async Task<UpdateCheckResult> CheckForUpdatesAsync(CancellationToken ct = default)
    {
        try
        {
            // 1. Önce GitHub Releases (latest) kontrolü
            UpdateCheckResult? releaseResult = await TryCheckLatestReleaseAsync(ct).ConfigureAwait(false);
            if (releaseResult != null && releaseResult.IsUpdateAvailable)
                return releaseResult;

            // 2. Doğrudan branch push (main / master) kontrolü
            UpdateCheckResult? branchResult = await TryCheckBranchFilesAsync("main", ct).ConfigureAwait(false)
                ?? await TryCheckBranchFilesAsync("master", ct).ConfigureAwait(false);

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

    private async Task<UpdateCheckResult?> TryCheckLatestReleaseAsync(CancellationToken ct)
    {
        string url = $"https://api.github.com/repos/{RepoOwner}/{RepoName}/releases/latest";
        using HttpResponseMessage resp = await _http.GetAsync(url, ct).ConfigureAwait(false);
        if (!resp.IsSuccessStatusCode) return null;

        using JsonDocument doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync(ct).ConfigureAwait(false));
        JsonElement root = doc.RootElement;

        string tag = root.TryGetProperty("tag_name", out var tagEl) ? (tagEl.GetString() ?? "") : "";
        if (!TryParseSemVer(tag, out Version? remoteVer) || remoteVer == null || remoteVer <= CurrentVersion)
            return null;

        var downloads = new List<UpdateDownloadFile>();
        if (root.TryGetProperty("assets", out var assetsEl) && assetsEl.ValueKind == JsonValueKind.Array)
        {
            foreach (JsonElement asset in assetsEl.EnumerateArray())
            {
                string name = asset.TryGetProperty("name", out var n) ? (n.GetString() ?? "") : "";
                string dl = asset.TryGetProperty("browser_download_url", out var u) ? (u.GetString() ?? "") : "";
                if (string.IsNullOrEmpty(dl)) continue;

                if (name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
                {
                    downloads.Add(new UpdateDownloadFile
                    {
                        FileName = "RazerBarracudaXDriver.exe",
                        DownloadUrl = dl
                    });
                    break;
                }
            }
        }

        if (downloads.Count == 0) return null;

        string notes = root.TryGetProperty("body", out var bodyEl) ? (bodyEl.GetString() ?? "").Trim() : "";
        return new UpdateCheckResult
        {
            IsUpdateAvailable = true,
            CurrentVersion = CurrentVersionString,
            LatestVersion = $"{remoteVer.Major}.{remoteVer.Minor}.{remoteVer.Build}",
            Summary = string.IsNullOrEmpty(notes) ? $"Yeni GitHub sürümü mevcut: v{remoteVer}" : notes,
            SourceDescription = $"GitHub Release ({tag})",
            FilesToDownload = downloads
        };
    }

    private async Task<UpdateCheckResult?> TryCheckBranchFilesAsync(string branch, CancellationToken ct)
    {
        string contentsUrl = $"https://api.github.com/repos/{RepoOwner}/{RepoName}/contents?ref={branch}";
        using HttpResponseMessage resp = await _http.GetAsync(contentsUrl, ct).ConfigureAwait(false);
        if (!resp.IsSuccessStatusCode) return null;

        using JsonDocument doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync(ct).ConfigureAwait(false));
        if (doc.RootElement.ValueKind != JsonValueKind.Array) return null;

        var repoFiles = new Dictionary<string, (string Sha, string DownloadUrl)>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonElement item in doc.RootElement.EnumerateArray())
        {
            string name = item.TryGetProperty("name", out var n) ? (n.GetString() ?? "") : "";
            string sha = item.TryGetProperty("sha", out var s) ? (s.GetString() ?? "") : "";
            string dl = item.TryGetProperty("download_url", out var u) ? (u.GetString() ?? "") : "";
            if (!string.IsNullOrEmpty(name) && !string.IsNullOrEmpty(dl))
                repoFiles[name] = (sha, dl);
        }

        if (!repoFiles.ContainsKey("RazerBarracudaXDriver.exe"))
            return null;

        // 2a. version.json varsa sürümü kontrol et
        Version? remoteVersion = null;
        string remoteNotes = string.Empty;
        if (repoFiles.TryGetValue("version.json", out var verFile))
        {
            try
            {
                string verContent = await _http.GetStringAsync(verFile.DownloadUrl, ct).ConfigureAwait(false);
                using JsonDocument verDoc = JsonDocument.Parse(verContent);
                if (verDoc.RootElement.TryGetProperty("version", out var vEl) &&
                    TryParseSemVer(vEl.GetString(), out Version? parsed))
                {
                    remoteVersion = parsed;
                }
                if (verDoc.RootElement.TryGetProperty("notes", out var nEl))
                    remoteNotes = nEl.GetString() ?? string.Empty;
            }
            catch { }
        }

        bool updateByVersion = remoteVersion != null && remoteVersion > CurrentVersion;

        // 2b. version.json artırılmadan doğrudan .dll / .exe pushlandıysa Git Blob SHA + commit tarihini karşılaştır
        bool updateByHash = false;
        string targetBinary = repoFiles.ContainsKey("RazerBarracudaXDriver.dll")
            ? "RazerBarracudaXDriver.dll"
            : "RazerBarracudaXDriver.exe";

        string localBinaryPath = Path.Combine(AppContext.BaseDirectory, targetBinary);
        if (!updateByVersion && File.Exists(localBinaryPath) && repoFiles.TryGetValue(targetBinary, out var remoteBin))
        {
            string localSha = ComputeGitBlobSha1(localBinaryPath);
            if (!string.Equals(localSha, remoteBin.Sha, StringComparison.OrdinalIgnoreCase))
            {
                // Geliştiricinin henüz pushlamadığı yerel derlemesinde yanlış uyarı vermemek için son commit tarihini kontrol et
                DateTime? remoteCommitUtc = await TryGetFileCommitDateUtcAsync(branch, targetBinary, ct).ConfigureAwait(false);
                DateTime localWriteUtc = File.GetLastWriteTimeUtc(localBinaryPath);
                if (!remoteCommitUtc.HasValue || remoteCommitUtc.Value > localWriteUtc.AddSeconds(30))
                    updateByHash = true;
            }
        }

        if (!updateByVersion && !updateByHash)
        {
            return new UpdateCheckResult
            {
                IsUpdateAvailable = false,
                CurrentVersion = CurrentVersionString,
                LatestVersion = remoteVersion != null
                    ? $"{remoteVersion.Major}.{remoteVersion.Minor}.{remoteVersion.Build}"
                    : CurrentVersionString,
                Summary = $"Güncel sürüm kullanıyorsunuz (v{CurrentVersionString})."
            };
        }

        var filesToDownload = new List<UpdateDownloadFile>();
        foreach (string fname in RuntimeFileNames)
        {
            if (repoFiles.TryGetValue(fname, out var f))
            {
                filesToDownload.Add(new UpdateDownloadFile
                {
                    FileName = fname,
                    DownloadUrl = f.DownloadUrl
                });
            }
        }

        string latestLabel = remoteVersion != null
            ? $"{remoteVersion.Major}.{remoteVersion.Minor}.{remoteVersion.Build}"
            : $"{CurrentVersionString}+";

        return new UpdateCheckResult
        {
            IsUpdateAvailable = true,
            CurrentVersion = CurrentVersionString,
            LatestVersion = latestLabel,
            Summary = string.IsNullOrWhiteSpace(remoteNotes)
                ? $"GitHub ({branch}) üzerinde yeni güncelleme bulundu!"
                : remoteNotes,
            SourceDescription = $"GitHub ({branch})",
            FilesToDownload = filesToDownload
        };
    }

    private async Task<DateTime?> TryGetFileCommitDateUtcAsync(string branch, string path, CancellationToken ct)
    {
        try
        {
            string url = $"https://api.github.com/repos/{RepoOwner}/{RepoName}/commits?sha={branch}&path={Uri.EscapeDataString(path)}&per_page=1";
            using HttpResponseMessage resp = await _http.GetAsync(url, ct).ConfigureAwait(false);
            if (!resp.IsSuccessStatusCode) return null;

            using JsonDocument doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync(ct).ConfigureAwait(false));
            if (doc.RootElement.ValueKind != JsonValueKind.Array || doc.RootElement.GetArrayLength() == 0)
                return null;

            JsonElement first = doc.RootElement[0];
            if (first.TryGetProperty("commit", out var c) &&
                c.TryGetProperty("committer", out var cm) &&
                cm.TryGetProperty("date", out var dt) &&
                DateTime.TryParse(dt.GetString(), null, System.Globalization.DateTimeStyles.AdjustToUniversal, out DateTime parsed))
            {
                return parsed;
            }
        }
        catch { }
        return null;
    }

    /// <summary>
    /// Yeni sürüm dosyalarını geçici dizine indirir, doğrular ve mevcut uygulama dizinine uygulayıp
    /// uygulamayı otomatik olarak yeniden başlatan güncelleyiciyi çalıştırır.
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
                resp.EnsureSuccessStatusCode();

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

            // İndirilen .exe dosyasının geçerli Windows PE (MZ) dosyası olduğunu doğrula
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
            string scriptPath = Path.Combine(Path.GetTempPath(), $"rbx_apply_update_{batchId}.cmd");

            string script = $"""
                @echo off
                chcp 65001 >nul
                setlocal
                set "PID={currentPid}"
                set "SRC={stagingDir}"
                set "DST={appDir}"
                set /a tries=0
                :waitloop
                tasklist /FI "PID eq %PID%" 2>nul | find "%PID%" >nul
                if not errorlevel 1 (
                    set /a tries+=1
                    if %tries% GEQ 20 goto apply
                    timeout /t 1 /nobreak >nul
                    goto waitloop
                )
                :apply
                xcopy /Y /Q "%SRC%\*" "%DST%\" >nul
                start "" /D "%DST%" "%DST%\RazerBarracudaXDriver.exe"
                rmdir /S /Q "%SRC%" >nul 2>&1
                del "%~f0" >nul 2>&1
                """;

            File.WriteAllText(scriptPath, script, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));

            Process.Start(new ProcessStartInfo
            {
                FileName = "cmd.exe",
                Arguments = $"/c \"{scriptPath}\"",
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

    public static string ComputeGitBlobSha1(string filePath)
    {
        byte[] content = File.ReadAllBytes(filePath);
        byte[] header = Encoding.ASCII.GetBytes($"blob {content.Length}\0");
        byte[] full = new byte[header.Length + content.Length];
        Buffer.BlockCopy(header, 0, full, 0, header.Length);
        Buffer.BlockCopy(content, 0, full, header.Length, content.Length);
        return Convert.ToHexString(SHA1.HashData(full)).ToLowerInvariant();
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

    public void Dispose() => _http.Dispose();
}
