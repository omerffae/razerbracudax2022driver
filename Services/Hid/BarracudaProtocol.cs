using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using RazerBarracudaXDriver.Models;

namespace RazerBarracudaXDriver.Services.Hid;

public sealed record HeadsetProtocolSnapshot(
    int BatteryPercent,
    bool IsCharging,
    int? Millivolts,
    string FirmwareVersion,
    EqPresetId EqPreset,
    int[] CustomEqBands,
    int StandbyMinutes,
    bool GamingMode,
    bool DoNotDisturb,
    ushort DonglePid,
    string DongleDescription);

public sealed record BatteryQuickReading(
    int BatteryPercent,
    bool IsCharging,
    int? Millivolts,
    ushort DonglePid,
    string DongleDescription);

public sealed record UnsolicitedHeadsetEvent(byte CommandId, byte Value);

/// <summary>
/// Razer Barracuda X (2022) 2.4 GHz USB alıcı (YS-Tech 1532:0550 ve Macronix 1532:0552)
/// Airoha RACE + Customer-Data HID protokol katmanı.
/// </summary>
public static class BarracudaProtocol
{
    public const ushort RazerVid = 0x1532;
    public const ushort PidYsTech = 0x0550;
    public const ushort PidMacronix = 0x0552;
    public const ushort Pid2021Unsupported = 0x0536;
    public const ushort PidChromaUnsupported = 0x0574;

    public const ushort VendorUsagePage = 0xFF00;
    public const byte ReportIdYsTech = 0x02;
    public const byte ReportIdMacronix = 0x01;
    public const int ReportLength = 64;

    // Customer-Data GET komut kimlikleri (SET = GET | 0x80)
    public const byte CmdVersion = 0x02;
    public const byte CmdEqPreset = 0x13;
    public const byte CmdGamingMode = 0x14;
    public const byte CmdCustomEq = 0x15;
    public const byte CmdLinkEvent = 0x20;
    public const byte CmdBattery = 0x21;
    public const byte CmdDoNotDisturb = 0x27;
    public const byte CmdCable = 0x2A;
    public const byte CmdStandby = 0x2C;

    // Airoha RACE GET_BATTERY (millivolt fallback)
    private const byte RaceGetBatteryVoltage = 0x31;

    public static readonly string[] EqBandLabels =
        ["31 Hz", "63 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz", "16 kHz"];

    public static readonly int[] ValidStandbyMinutes = [0, 5, 15, 30, 45, 60];

    public static readonly HashSet<byte> ValidEqPresets =
        [(byte)EqPresetId.Flat, (byte)EqPresetId.Game, (byte)EqPresetId.Music, (byte)EqPresetId.Movie, (byte)EqPresetId.Custom];

    private static readonly int[] VoltageCurve = [3300, 3680, 3750, 3790, 3830, 3870, 3910, 3960, 4020, 4080, 4150];

    private static readonly HashSet<ushort> SupportedPids = [PidYsTech, PidMacronix];
    private static readonly HashSet<ushort> UnsupportedKnownPids = [Pid2021Unsupported, PidChromaUnsupported];

    private static readonly object SeqLock = new();
    private static byte _sequence;

    private static readonly Mutex DongleMutex = new(false, @"Local\RazerBarracudaXDriver.Dongle");

    public static Action<string>? TraceLog { get; set; }

    public static string GetDongleDescription(ushort pid) => pid switch
    {
        PidYsTech => "Razer Barracuda X (2022) — 2.4 GHz YS-Tech Alıcı (0550)",
        PidMacronix => "Razer Barracuda X (2022) — 2.4 GHz Macronix Alıcı (0552)",
        Pid2021Unsupported => "Razer Barracuda X (2021) — Desteklenmeyen Alıcı (0536)",
        PidChromaUnsupported => "Razer Barracuda X Chroma — Desteklenmeyen Alıcı (0574)",
        _ => $"Razer USB Alıcı (0x{pid:X4})"
    };

    public static byte GetReportId(ushort pid) => pid == PidMacronix ? ReportIdMacronix : ReportIdYsTech;

    public static List<HidDeviceInfo> FindControlInterfaces()
    {
        return Win32Hid.Enumerate(RazerVid, SupportedPids)
            .Where(i => i.UsagePage == VendorUsagePage && i.InputReportByteLength > 0 && i.OutputReportByteLength > 0)
            .OrderBy(i => i.InputReportByteLength == ReportLength && i.OutputReportByteLength == ReportLength ? 0 : 1)
            .ToList();
    }

    public static ushort? FindUnsupportedKnownDongle()
    {
        HidDeviceInfo? other = Win32Hid.Enumerate(RazerVid, UnsupportedKnownPids).FirstOrDefault();
        return other?.ProductId;
    }

    public static ushort Crc16Xmodem(ReadOnlySpan<byte> data)
    {
        ushort crc = 0;
        foreach (byte b in data)
        {
            crc ^= (ushort)(b << 8);
            for (int i = 0; i < 8; i++)
                crc = (ushort)((crc & 0x8000) != 0 ? (crc << 1) ^ 0x1021 : crc << 1);
        }
        return crc;
    }

    public static byte[] BuildYsTechFrame(ReadOnlySpan<byte> racePayload, int reportLen = ReportLength)
    {
        var frame = new byte[reportLen];
        frame[0] = ReportIdYsTech;
        frame[1] = 0x80;
        frame[2] = (byte)racePayload.Length;
        racePayload.CopyTo(frame.AsSpan(5));
        ushort crc = Crc16Xmodem(frame);
        frame[3] = (byte)(crc & 0xFF);
        frame[4] = (byte)(crc >> 8);
        return frame;
    }

    public static byte[] BuildMacronixFrame(ReadOnlySpan<byte> racePayload, int reportLen = ReportLength)
    {
        var frame = new byte[reportLen];
        frame[0] = ReportIdMacronix;
        frame[1] = 0x80;
        frame[2] = (byte)racePayload.Length;
        racePayload.CopyTo(frame.AsSpan(3));
        return frame;
    }

    public static byte[] ExtractChunk(byte[] report, byte reportId)
    {
        if (reportId == ReportIdYsTech && report.Length >= 2 && report[0] == ReportIdYsTech)
        {
            int len = Math.Min(report[1], report.Length - 2);
            if (len <= 0) return [];
            var chunk = new byte[len];
            Array.Copy(report, 2, chunk, 0, len);
            return chunk;
        }

        if (reportId == ReportIdMacronix && report.Length >= 3 && report[0] == ReportIdMacronix && report[1] == 0x80)
        {
            int len = Math.Min(report[2], report.Length - 3);
            if (len <= 0) return [];
            var chunk = new byte[len];
            Array.Copy(report, 3, chunk, 0, len);
            return chunk;
        }

        return [];
    }

    public sealed class FrameAssembler
    {
        private readonly List<byte> _buf = new(128);

        public List<byte[]> Feed(ReadOnlySpan<byte> data)
        {
            foreach (byte b in data)
                _buf.Add(b);

            var frames = new List<byte[]>();
            while (true)
            {
                int start = FindHeader(_buf);
                if (start < 0)
                {
                    if (_buf.Count > 0 && _buf[^1] == 0x50)
                    {
                        _buf.Clear();
                        _buf.Add(0x50);
                    }
                    else
                    {
                        _buf.Clear();
                    }
                    return frames;
                }

                if (start > 0)
                    _buf.RemoveRange(0, start);

                if (_buf.Count < 10)
                    return frames;

                int payloadLen = _buf[8] | (_buf[9] << 8);
                int totalLen = 10 + payloadLen;
                if (payloadLen < 0 || totalLen > 512)
                {
                    _buf.RemoveRange(0, 2);
                    continue;
                }

                if (_buf.Count < totalLen)
                    return frames;

                var frame = new byte[totalLen];
                _buf.CopyTo(0, frame, 0, totalLen);
                _buf.RemoveRange(0, totalLen);
                frames.Add(frame);
            }
        }

        public void Clear() => _buf.Clear();

        private static int FindHeader(List<byte> buf)
        {
            for (int i = 0; i < buf.Count - 1; i++)
            {
                if (buf[i] == 0x50 && buf[i + 1] == 0x49)
                    return i;
            }
            return -1;
        }
    }

    public static UnsolicitedHeadsetEvent? ParseUnsolicitedEvent(byte[] frame)
    {
        if (frame.Length >= 14 && frame[0] == 0x50 && frame[1] == 0x49 && frame[2] == 0x08 && frame[11] == 0x02)
            return new UnsolicitedHeadsetEvent(frame[10], frame[13]);
        return null;
    }

    public static int VoltageToPercent(int mv)
    {
        if (mv <= VoltageCurve[0]) return 0;
        for (int i = 1; i < VoltageCurve.Length; i++)
        {
            if (mv < VoltageCurve[i])
                return (i - 1) * 10 + (mv - VoltageCurve[i - 1]) * 10 / (VoltageCurve[i] - VoltageCurve[i - 1]);
        }
        return 100;
    }

    public static void ValidateSetting(byte cmd, byte[] values)
    {
        if (cmd == CmdCustomEq)
        {
            if (values.Length != EqBandLabels.Length || values.Any(v => v > 10))
                throw new ArgumentException("Özel EQ 10 bant ve 0-10 aralığında olmalıdır.");
            return;
        }

        if (values.Length != 1)
            throw new ArgumentException($"Komut 0x{cmd:X2} tek bayt değer bekler.");

        byte val = values[0];
        bool ok = cmd switch
        {
            CmdEqPreset => ValidEqPresets.Contains(val),
            CmdGamingMode => val is 0 or 1,
            CmdDoNotDisturb => val is 0 or 1,
            CmdStandby => ValidStandbyMinutes.Contains(val),
            _ => false
        };

        if (!ok)
            throw new ArgumentException($"Komut 0x{cmd:X2} için geçersiz değer: 0x{val:X2}.");
    }

    private static byte NextSequence()
    {
        lock (SeqLock)
        {
            _sequence = (byte)(_sequence % 127 + 1);
            return _sequence;
        }
    }

    private static T? ExecuteInRemoteMode<T>(
        Func<HidDeviceSession, FrameAssembler, byte, T?> action,
        out ConnectionStatus failureReason,
        out HidDeviceInfo? matchedDongle,
        CancellationToken ct = default) where T : class
    {
        failureReason = ConnectionStatus.DongleNotFound;
        matchedDongle = null;

        bool acquired = false;
        try
        {
            try
            {
                acquired = DongleMutex.WaitOne(TimeSpan.FromSeconds(10));
            }
            catch (AbandonedMutexException)
            {
                acquired = true;
            }

            if (!acquired)
            {
                failureReason = ConnectionStatus.DisconnectedOrOff;
                return null;
            }

            List<HidDeviceInfo> candidates = FindControlInterfaces();
            if (candidates.Count == 0)
            {
                ushort? other = FindUnsupportedKnownDongle();
                failureReason = other.HasValue
                    ? ConnectionStatus.UnsupportedDongle
                    : ConnectionStatus.DongleNotFound;
                return null;
            }

            foreach (HidDeviceInfo info in candidates)
            {
                ct.ThrowIfCancellationRequested();
                matchedDongle = info;
                byte reportId = GetReportId(info.ProductId);

                try
                {
                    using var session = new HidDeviceSession(info, readOnly: false);
                    session.Flush();
                    var assembler = new FrameAssembler();

                    if (reportId == ReportIdMacronix)
                        TryMacronixHandshake(session, ct);

                    byte[]? remoteReply = SendRemoteMode(session, assembler, reportId, enable: true, ct);
                    if (remoteReply == null || remoteReply.Length < 13 || remoteReply[12] != 0x00)
                    {
                        failureReason = ConnectionStatus.DisconnectedOrOff;
                        continue;
                    }

                    try
                    {
                        T? result = action(session, assembler, reportId);
                        if (result != null)
                        {
                            failureReason = ConnectionStatus.Connected;
                            return result;
                        }
                        failureReason = ConnectionStatus.DisconnectedOrOff;
                    }
                    finally
                    {
                        try
                        {
                            SendRemoteMode(session, assembler, reportId, enable: false, CancellationToken.None);
                        }
                        catch
                        {
                            // Çıkış sırasında bağlantı koptuysa sessizce yoksay
                        }
                    }
                }
                catch (IOException ex)
                {
                    Trace($"IO hatası ({info}): {ex.Message}");
                    failureReason = ConnectionStatus.DisconnectedOrOff;
                }
            }

            return null;
        }
        finally
        {
            if (acquired)
            {
                try { DongleMutex.ReleaseMutex(); } catch { }
            }
        }
    }

    public static HeadsetProtocolSnapshot? ReadFullSnapshot(
        out ConnectionStatus failureReason,
        out HidDeviceInfo? dongleInfo,
        CancellationToken ct = default)
    {
        return ExecuteInRemoteMode((session, assembler, reportId) =>
        {
            byte[]? batBytes = GetCustomerData(session, assembler, reportId, CmdBattery, ct);
            byte[]? cableBytes = GetCustomerData(session, assembler, reportId, CmdCable, ct);
            int? mv = ReadBatteryVoltage(session, assembler, reportId, ct);

            int percent;
            if (batBytes is { Length: >= 1 } && batBytes[0] <= 100)
                percent = batBytes[0];
            else if (mv.HasValue)
                percent = VoltageToPercent(mv.Value);
            else
                return null;

            bool charging = cableBytes is { Length: >= 1 } && cableBytes[0] == 0x01;

            byte[]? verBytes = GetCustomerData(session, assembler, reportId, CmdVersion, ct);
            string version = verBytes is { Length: >= 4 }
                ? $"{verBytes[0]}.{verBytes[1]}.{verBytes[2]}.{verBytes[3]}"
                : "--";

            byte[]? eqPresetBytes = GetCustomerData(session, assembler, reportId, CmdEqPreset, ct);
            EqPresetId preset = eqPresetBytes is { Length: >= 1 } && ValidEqPresets.Contains(eqPresetBytes[0])
                ? (EqPresetId)eqPresetBytes[0]
                : EqPresetId.Flat;

            byte[]? customEqBytes = GetCustomerData(session, assembler, reportId, CmdCustomEq, ct);
            int[] bands = customEqBytes is { Length: >= 10 }
                ? customEqBytes.Take(10).Select(b => Math.Clamp((int)b, 0, 10)).ToArray()
                : [5, 5, 5, 5, 5, 5, 5, 5, 5, 5];

            byte[]? standbyBytes = GetCustomerData(session, assembler, reportId, CmdStandby, ct);
            int standby = standbyBytes is { Length: >= 1 } && ValidStandbyMinutes.Contains(standbyBytes[0])
                ? standbyBytes[0]
                : 15;

            byte[]? gamingBytes = GetCustomerData(session, assembler, reportId, CmdGamingMode, ct);
            bool gaming = gamingBytes is { Length: >= 1 } && gamingBytes[0] == 0x01;

            byte[]? dndBytes = GetCustomerData(session, assembler, reportId, CmdDoNotDisturb, ct);
            bool dnd = dndBytes is { Length: >= 1 } && dndBytes[0] == 0x01;

            return new HeadsetProtocolSnapshot(
                percent, charging, mv, version, preset, bands, standby, gaming, dnd,
                session.Info.ProductId, GetDongleDescription(session.Info.ProductId));
        }, out failureReason, out dongleInfo, ct);
    }

    public static BatteryQuickReading? ReadBatteryQuick(
        out ConnectionStatus failureReason,
        out HidDeviceInfo? dongleInfo,
        CancellationToken ct = default)
    {
        return ExecuteInRemoteMode((session, assembler, reportId) =>
        {
            byte[]? batBytes = GetCustomerData(session, assembler, reportId, CmdBattery, ct);
            byte[]? cableBytes = GetCustomerData(session, assembler, reportId, CmdCable, ct);
            int? mv = null;

            int percent;
            if (batBytes is { Length: >= 1 } && batBytes[0] <= 100)
            {
                percent = batBytes[0];
            }
            else
            {
                mv = ReadBatteryVoltage(session, assembler, reportId, ct);
                if (!mv.HasValue) return null;
                percent = VoltageToPercent(mv.Value);
            }

            bool charging = cableBytes is { Length: >= 1 } && cableBytes[0] == 0x01;
            return new BatteryQuickReading(
                percent, charging, mv,
                session.Info.ProductId, GetDongleDescription(session.Info.ProductId));
        }, out failureReason, out dongleInfo, ct);
    }

    public static bool? WriteSettings(
        IReadOnlyList<(byte Cmd, byte[] Values)> changes,
        out ConnectionStatus failureReason,
        CancellationToken ct = default)
    {
        foreach (var (cmd, values) in changes)
            ValidateSetting(cmd, values);

        var boxed = ExecuteInRemoteMode<WriteBox>((session, assembler, reportId) =>
        {
            foreach (var (cmd, values) in changes)
            {
                if (!SetCustomerData(session, assembler, reportId, cmd, values, ct))
                    return new WriteBox(false);
            }
            return new WriteBox(true);
        }, out failureReason, out _, ct);

        return boxed?.Success;
    }

    private sealed record WriteBox(bool Success);

    private static void TryMacronixHandshake(HidDeviceSession session, CancellationToken ct)
    {
        var req = new byte[] { ReportIdMacronix, 0x40 };
        Trace($"> {Convert.ToHexString(req)}");
        if (!session.Write(req, 500, ct)) return;

        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < 500 && !ct.IsCancellationRequested)
        {
            int rem = Math.Max(1, 500 - (int)sw.ElapsedMilliseconds);
            byte[]? r = session.Read(rem, ct);
            if (r == null) break;
            if (r.Length >= 4 && r[0] == ReportIdMacronix && r[1] == 0x40)
                return;
        }
    }

    private static bool SendCommandRaw(HidDeviceSession session, byte reportId, byte[] racePayload, CancellationToken ct)
    {
        int outLen = session.Info.OutputReportByteLength > 0 ? session.Info.OutputReportByteLength : ReportLength;
        if (reportId == ReportIdMacronix)
        {
            byte[] frame = BuildMacronixFrame(racePayload, outLen);
            Trace($"> {Convert.ToHexString(frame.AsSpan(0, Math.Min(3 + racePayload.Length, frame.Length)))}");
            return session.Write(frame, 800, ct);
        }

        byte[] ysFrame = BuildYsTechFrame(racePayload, outLen);
        for (int attempt = 0; attempt < 5; attempt++)
        {
            if (attempt > 0) Thread.Sleep(50);
            Trace($"> {Convert.ToHexString(ysFrame.AsSpan(0, Math.Min(5 + racePayload.Length, ysFrame.Length)))}");
            if (!session.Write(ysFrame, 800, ct)) return false;

            byte[]? ack = session.GetInputReport(ReportIdYsTech);
            if (ack == null || ack.Length < 2) return false;
            Trace($"? {ack[0]:X2} {ack[1]:X2}");

            if (ack[1] == (byte)'O') return true;
            if (ack[1] != (byte)'F') return false;
        }

        return false;
    }

    private static byte[]? SendRace(
        HidDeviceSession session,
        FrameAssembler assembler,
        byte reportId,
        byte group,
        byte[] body,
        Func<byte[], byte, bool> matcher,
        int timeoutMs,
        CancellationToken ct)
    {
        byte seq = NextSequence();
        var race = new byte[4 + body.Length];
        race[0] = 0x50;
        race[1] = 0x41;
        race[2] = group;
        race[3] = seq;
        Array.Copy(body, 0, race, 4, body.Length);

        if (!SendCommandRaw(session, reportId, race, ct))
            return null;

        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < timeoutMs && !ct.IsCancellationRequested)
        {
            int remaining = Math.Max(1, timeoutMs - (int)sw.ElapsedMilliseconds);
            byte[]? report = session.Read(remaining, ct);
            if (report == null) continue;

            Trace($"< {Convert.ToHexString(report.AsSpan(0, Math.Min(report.Length, 32)))}");
            byte[] chunk = ExtractChunk(report, reportId);
            if (chunk.Length == 0) continue;

            foreach (byte[] frame in assembler.Feed(chunk))
            {
                if (frame.Length >= 12 && matcher(frame, seq))
                    return frame;
            }
        }

        return null;
    }

    private static byte[]? SendRemoteMode(
        HidDeviceSession session, FrameAssembler assembler, byte reportId, bool enable, CancellationToken ct)
    {
        return SendRace(
            session, assembler, reportId,
            group: 0x0E,
            body: [0x02, 0xE1, (byte)(enable ? 0x01 : 0x00)],
            matcher: (f, seq) => f.Length >= 13 && f[10] == 0x0E && f[11] == (byte)(0x80 | seq),
            timeoutMs: 800,
            ct);
    }

    private static byte[]? GetCustomerData(
        HidDeviceSession session, FrameAssembler assembler, byte reportId, byte cmd, CancellationToken ct)
    {
        byte[]? frame = SendRace(
            session, assembler, reportId,
            group: 0x08,
            body: [0x03, cmd, 0x00, 0x00],
            matcher: (f, _) => f.Length >= 13 && f[2] == 0x08 && f[10] == cmd && f[11] == 0x01,
            timeoutMs: 1500,
            ct);

        if (frame == null || frame.Length < 13) return null;
        int valLen = frame[12];
        if (frame.Length < 13 + valLen) return null;

        var val = new byte[valLen];
        Array.Copy(frame, 13, val, 0, valLen);
        return val;
    }

    private static bool SetCustomerData(
        HidDeviceSession session, FrameAssembler assembler, byte reportId, byte cmd, byte[] values, CancellationToken ct)
    {
        byte setCmd = (byte)(cmd | 0x80);
        var body = new byte[4 + values.Length];
        body[0] = (byte)(3 + values.Length);
        body[1] = setCmd;
        body[2] = 0x00;
        body[3] = (byte)values.Length;
        Array.Copy(values, 0, body, 4, values.Length);

        SendRace(
            session, assembler, reportId,
            group: 0x08,
            body: body,
            matcher: (f, _) => f.Length >= 12 && f[2] == 0x08 && f[10] == setCmd,
            timeoutMs: 1500,
            ct);

        byte[]? readback = GetCustomerData(session, assembler, reportId, cmd, ct);
        return readback != null && readback.SequenceEqual(values);
    }

    private static int? ReadBatteryVoltage(
        HidDeviceSession session, FrameAssembler assembler, byte reportId, CancellationToken ct)
    {
        byte[]? frame = SendRace(
            session, assembler, reportId,
            group: 0x06,
            body: [0x01, 0x00, RaceGetBatteryVoltage],
            matcher: (f, seq) => f.Length >= 15 && f[10] == 0x06 && f[11] == (byte)(0x80 | seq),
            timeoutMs: 600,
            ct);

        if (frame == null || frame.Length < 15 || frame[12] != 0x00)
            return null;

        int mv = frame[13] | (frame[14] << 8);
        return mv is >= 2500 and <= 4500 ? mv : null;
    }

    private static void Trace(string line) => TraceLog?.Invoke(line);

    /// <summary>
    /// Birim testi: CRC-16/XMODEM, YS-Tech & Macronix çerçeve ayrıştırma, bölünmüş paket birleştirme ve doğrulama.
    /// </summary>
    public static void RunSelfTest()
    {
        // 1. CRC-16/XMODEM standard test vector ("123456789" -> 0x31C3)
        ushort crc = Crc16Xmodem("123456789"u8);
        if (crc != 0x31C3)
            throw new InvalidOperationException($"CRC-16/XMODEM hatası: 0x{crc:X4} != 0x31C3");

        // 2. YS-Tech ACK + Battery reply (0x26 = 38%) tek raporda
        byte[] ack = Convert.FromHexString("504901C05931290103000E8400");
        byte[] reply = Convert.FromHexString("504908FAB8CE1701040021010126");
        var combined = new byte[2 + ack.Length + reply.Length];
        combined[0] = ReportIdYsTech;
        combined[1] = (byte)(ack.Length + reply.Length);
        Array.Copy(ack, 0, combined, 2, ack.Length);
        Array.Copy(reply, 0, combined, 2 + ack.Length, reply.Length);

        var asm = new FrameAssembler();
        var frames = asm.Feed(ExtractChunk(combined, ReportIdYsTech));
        if (frames.Count != 2 || !frames[0].SequenceEqual(ack) || !frames[1].SequenceEqual(reply))
            throw new InvalidOperationException("YS-Tech çoklu çerçeve ayrıştırma hatası.");
        if (ParseUnsolicitedEvent(frames[0]) != null || ParseUnsolicitedEvent(frames[1]) != null)
            throw new InvalidOperationException("Yanıt paketi yanlışlıkla olay olarak işaretlendi.");

        // 3. Kablo takılma unsolicited olayı (Pil %53 + Cable=1)
        byte[] plugged = Convert.FromHexString("021C504908FC042D6700040021020135504908FD042D670004002A020101");
        var evFrames = new FrameAssembler().Feed(ExtractChunk(plugged, ReportIdYsTech));
        var events = evFrames.Select(ParseUnsolicitedEvent).Where(e => e != null).ToList();
        if (events.Count != 2 || events[0]!.CommandId != CmdBattery || events[0]!.Value != 0x35 ||
            events[1]!.CommandId != CmdCable || events[1]!.Value != 0x01)
            throw new InvalidOperationException("Unsolicited olay ayrıştırma hatası.");

        // 4. Macronix iki rapora bölünmüş link olayı (0x20 = 0)
        byte[] link = Convert.FromHexString("504908F70D326900040020020100");
        var m1 = new byte[3 + 6]; m1[0] = ReportIdMacronix; m1[1] = 0x80; m1[2] = 6; Array.Copy(link, 0, m1, 3, 6);
        var m2 = new byte[3 + 8]; m2[0] = ReportIdMacronix; m2[1] = 0x80; m2[2] = 8; Array.Copy(link, 6, m2, 3, 8);
        var mAsm = new FrameAssembler();
        if (mAsm.Feed(ExtractChunk(m1, ReportIdMacronix)).Count != 0)
            throw new InvalidOperationException("Bölünmüş Macronix paketi erken tamamlandı.");
        var mFrames = mAsm.Feed(ExtractChunk(m2, ReportIdMacronix));
        if (mFrames.Count != 1 || ParseUnsolicitedEvent(mFrames[0]) != new UnsolicitedHeadsetEvent(CmdLinkEvent, 0))
            throw new InvalidOperationException("Bölünmüş Macronix paketi birleştirme hatası.");

        // 5. Ayar doğrulama kontrolleri
        var badCases = new (byte, byte[])[]
        {
            (CmdStandby, [7]),
            (CmdEqPreset, [1]),
            (CmdGamingMode, [2]),
            (CmdCustomEq, [5, 5, 5, 5, 5, 5, 5, 5, 5]),
            (CmdCustomEq, [11, 5, 5, 5, 5, 5, 5, 5, 5, 5])
        };
        foreach (var (cmd, vals) in badCases)
        {
            bool threw = false;
            try { ValidateSetting(cmd, vals); }
            catch (ArgumentException) { threw = true; }
            if (!threw) throw new InvalidOperationException($"Geçersiz ayar reddedilmedi: 0x{cmd:X2}");
        }

        // 6. Voltaj eğrisi kontrolü
        if (VoltageToPercent(3300) != 0 || VoltageToPercent(4150) != 100 || VoltageToPercent(3975) is < 65 or > 78)
            throw new InvalidOperationException("Voltaj-yüzde dönüşüm hatası.");
    }
}
