using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json;
using RazerBarracudaXDriver.Models;

namespace RazerBarracudaXDriver.Services.Storage;

public sealed class AppDataStorageService
{
    private static readonly JsonSerializerOptions JsonOpts = new()
    {
        WriteIndented = true,
        PropertyNameCaseInsensitive = true
    };

    private readonly object _fileLock = new();

    public string DataDirectory { get; }
    public string SettingsPath { get; }
    public string EqProfilesPath { get; }
    public string HistoryJsonPath { get; }
    public string HistoryCsvPath { get; }

    public AppDataStorageService(string? customDirectory = null)
    {
        DataDirectory = customDirectory ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
            "RazerBarracudaXDriver");
        Directory.CreateDirectory(DataDirectory);

        SettingsPath = Path.Combine(DataDirectory, "settings.json");
        EqProfilesPath = Path.Combine(DataDirectory, "eq_profiles.json");
        HistoryJsonPath = Path.Combine(DataDirectory, "battery_history.json");
        HistoryCsvPath = Path.Combine(DataDirectory, "battery_history.csv");
    }

    public AppSettings LoadSettings()
    {
        lock (_fileLock)
        {
            try
            {
                if (File.Exists(SettingsPath))
                {
                    string json = File.ReadAllText(SettingsPath, Encoding.UTF8);
                    return JsonSerializer.Deserialize<AppSettings>(json, JsonOpts) ?? new AppSettings();
                }
            }
            catch { }
            return new AppSettings();
        }
    }

    public void SaveSettings(AppSettings settings)
    {
        lock (_fileLock)
        {
            try
            {
                File.WriteAllText(SettingsPath, JsonSerializer.Serialize(settings, JsonOpts), Encoding.UTF8);
            }
            catch { }
        }
    }

    public List<CustomEqProfile> LoadEqProfiles()
    {
        lock (_fileLock)
        {
            try
            {
                if (File.Exists(EqProfilesPath))
                {
                    string json = File.ReadAllText(EqProfilesPath, Encoding.UTF8);
                    var loaded = JsonSerializer.Deserialize<List<CustomEqProfile>>(json, JsonOpts);
                    if (loaded != null && loaded.Count > 0)
                        return loaded;
                }
            }
            catch { }

            var defaults = CreateDefaultCustomProfiles();
            SaveEqProfiles(defaults);
            return defaults;
        }
    }

    public void SaveEqProfiles(List<CustomEqProfile> profiles)
    {
        lock (_fileLock)
        {
            try
            {
                File.WriteAllText(EqProfilesPath, JsonSerializer.Serialize(profiles, JsonOpts), Encoding.UTF8);
            }
            catch { }
        }
    }

    public List<BatteryHistoryEntry> LoadBatteryHistory()
    {
        lock (_fileLock)
        {
            try
            {
                if (File.Exists(HistoryJsonPath))
                {
                    string json = File.ReadAllText(HistoryJsonPath, Encoding.UTF8);
                    return JsonSerializer.Deserialize<List<BatteryHistoryEntry>>(json, JsonOpts) ?? [];
                }
            }
            catch { }
            return [];
        }
    }

    public List<BatteryHistoryEntry> AppendBatteryEvent(
        int batteryPercent, bool isCharging, string eventType, int? millivolts, bool alsoAppendCsv)
    {
        lock (_fileLock)
        {
            var list = LoadBatteryHistory();
            var entry = new BatteryHistoryEntry
            {
                Timestamp = DateTime.UtcNow,
                BatteryPercent = Math.Clamp(batteryPercent, 0, 100),
                IsCharging = isCharging,
                EventType = eventType,
                Millivolts = millivolts
            };

            // Son kayıtla birebir aynıysa ve 15 saniyeden yeniyse tekrar ekleme (gürültü önleme)
            if (list.Count > 0)
            {
                var last = list[^1];
                if (last.BatteryPercent == entry.BatteryPercent &&
                    last.IsCharging == entry.IsCharging &&
                    last.EventType == entry.EventType &&
                    (entry.Timestamp - last.Timestamp).TotalSeconds < 15)
                {
                    return list;
                }
            }

            list.Add(entry);
            if (list.Count > 5000)
                list.RemoveRange(0, list.Count - 5000);

            try
            {
                File.WriteAllText(HistoryJsonPath, JsonSerializer.Serialize(list, JsonOpts), Encoding.UTF8);
                if (alsoAppendCsv)
                    AppendCsvRow(HistoryCsvPath, entry);
            }
            catch { }

            return list;
        }
    }

    public void ExportHistoryToCsv(string destinationPath, IEnumerable<BatteryHistoryEntry> entries)
    {
        lock (_fileLock)
        {
            var sb = new StringBuilder();
            sb.AppendLine("TimestampLocal,TimestampUtc,BatteryPercent,IsCharging,EventType,Millivolts");
            foreach (var e in entries)
            {
                sb.AppendLine(FormatCsvRow(e));
            }
            File.WriteAllText(destinationPath, sb.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: true));
        }
    }

    public void ClearHistory()
    {
        lock (_fileLock)
        {
            try
            {
                File.WriteAllText(HistoryJsonPath, "[]", Encoding.UTF8);
                if (File.Exists(HistoryCsvPath))
                    File.Delete(HistoryCsvPath);
            }
            catch { }
        }
    }

    public static (double? EstimatedHoursLeft, string LastFullChargeText, int ChargeSessions) ComputeBatteryStats(
        List<BatteryHistoryEntry> history, int? currentPercent, bool isCharging)
    {
        int chargeSessions = history.Count(h => h.EventType == "Şarj Başladı");
        var lastFull = history.LastOrDefault(h => h.BatteryPercent >= 99);
        string lastFullText = lastFull != null
            ? lastFull.Timestamp.ToLocalTime().ToString("dd.MM HH:mm")
            : "Henüz yok";

        if (!currentPercent.HasValue || isCharging)
            return (null, lastFullText, chargeSessions);

        // Son deşarj segmentlerinden tüketim hızı hesapla; yeterli veri yoksa Barracuda X 2022 50 saat nominal eğrisi kullan
        double? drainPerHour = null;
        var recentDischarge = history
            .Where(h => !h.IsCharging && h.Timestamp >= DateTime.UtcNow.AddDays(-7))
            .OrderBy(h => h.Timestamp)
            .ToList();

        double totalHours = 0;
        double totalDrop = 0;
        for (int i = 1; i < recentDischarge.Count; i++)
        {
            var prev = recentDischarge[i - 1];
            var curr = recentDischarge[i];
            double dtHours = (curr.Timestamp - prev.Timestamp).TotalHours;
            int drop = prev.BatteryPercent - curr.BatteryPercent;
            if (dtHours is > 0.05 and < 6 && drop > 0 && drop <= 40)
            {
                totalHours += dtHours;
                totalDrop += drop;
            }
        }

        if (totalHours >= 0.5 && totalDrop >= 3)
            drainPerHour = totalDrop / totalHours;

        // Barracuda X (2022) nominal ~50 saat -> %2/saat
        double effectiveRate = drainPerHour is > 0.5 and < 15 ? drainPerHour.Value : 2.0;
        double estHours = Math.Max(0, currentPercent.Value / effectiveRate);
        return (Math.Round(estHours, 1), lastFullText, chargeSessions);
    }

    private static void AppendCsvRow(string path, BatteryHistoryEntry entry)
    {
        bool writeHeader = !File.Exists(path);
        using var sw = new StreamWriter(path, append: true, new UTF8Encoding(encoderShouldEmitUTF8Identifier: writeHeader));
        if (writeHeader)
            sw.WriteLine("TimestampLocal,TimestampUtc,BatteryPercent,IsCharging,EventType,Millivolts");
        sw.WriteLine(FormatCsvRow(entry));
    }

    private static string FormatCsvRow(BatteryHistoryEntry e)
    {
        string local = e.Timestamp.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture);
        string utc = e.Timestamp.ToUniversalTime().ToString("o", CultureInfo.InvariantCulture);
        string ev = e.EventType.Replace("\"", "\"\"");
        string mv = e.Millivolts?.ToString(CultureInfo.InvariantCulture) ?? "";
        return $"{local},{utc},{e.BatteryPercent},{(e.IsCharging ? "true" : "false")},\"{ev}\",{mv}";
    }

    private static List<CustomEqProfile> CreateDefaultCustomProfiles() =>
    [
        new CustomEqProfile
        {
            Name = "FPS Ayak Sesi",
            Bands = [3, 4, 4, 5, 6, 7, 8, 8, 7, 6],
            IsBuiltIn = true
        },
        new CustomEqProfile
        {
            Name = "Bas Güçlendirme",
            Bands = [8, 8, 7, 6, 5, 5, 5, 6, 6, 5],
            IsBuiltIn = true
        },
        new CustomEqProfile
        {
            Name = "Harman Dengeli",
            Bands = [5, 4, 3, 4, 5, 6, 6, 6, 5, 5],
            IsBuiltIn = true
        },
        new CustomEqProfile
        {
            Name = "Vokal & Sohbet",
            Bands = [3, 3, 4, 6, 7, 8, 7, 6, 4, 4],
            IsBuiltIn = true
        }
    ];
}
