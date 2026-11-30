using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;

namespace RazerBarracudaXDriver.Services.Audio;

/// <summary>
/// Razer Barracuda X (2022) kulaklığın arkasındaki fiziksel mikrofon mute tuşunu algılar.
/// Kulaklık fiziksel mute tuşuna basıldığında USB mikrofon ses akışını dijital sıfıra (0) keser;
/// bu monitör düşük CPU maliyetli paylaşımlı waveIn akışıyla fiziksel mute durumunu ve canlı mikrofon
/// sinyal seviyesini anlık olarak izler (Discord/OBS/oyunlarla çakışmaz).
/// </summary>
public sealed class PhysicalMicMonitor : IDisposable
{
    private const uint WAVE_FORMAT_PCM = 1;
    private const uint WHDR_DONE = 0x00000001;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WAVEINCAPS
    {
        public ushort wMid;
        public ushort wPid;
        public uint vDriverVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string szPname;
        public uint dwFormats;
        public ushort wChannels;
        public ushort wReserved1;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WAVEFORMATEX
    {
        public ushort wFormatTag;
        public ushort nChannels;
        public uint nSamplesPerSec;
        public uint nAvgBytesPerSec;
        public ushort nBlockAlign;
        public ushort wBitsPerSample;
        public ushort cbSize;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WAVEHDR
    {
        public IntPtr lpData;
        public uint dwBufferLength;
        public uint dwBytesRecorded;
        public IntPtr dwUser;
        public uint dwFlags;
        public uint dwLoops;
        public IntPtr lpNext;
        public IntPtr reserved;
    }

    [DllImport("winmm.dll")]
    private static extern uint waveInGetNumDevs();

    [DllImport("winmm.dll", CharSet = CharSet.Unicode)]
    private static extern uint waveInGetDevCaps(IntPtr uDeviceID, out WAVEINCAPS pwic, uint cbwic);

    [DllImport("winmm.dll")]
    private static extern uint waveInOpen(out IntPtr phwi, uint uDeviceID, ref WAVEFORMATEX pwfx, IntPtr dwCallback, IntPtr dwInstance, uint fdwOpen);

    [DllImport("winmm.dll")]
    private static extern uint waveInPrepareHeader(IntPtr hwi, ref WAVEHDR pwh, uint cbwh);

    [DllImport("winmm.dll")]
    private static extern uint waveInAddBuffer(IntPtr hwi, ref WAVEHDR pwh, uint cbwh);

    [DllImport("winmm.dll")]
    private static extern uint waveInStart(IntPtr hwi);

    [DllImport("winmm.dll")]
    private static extern uint waveInStop(IntPtr hwi);

    [DllImport("winmm.dll")]
    private static extern uint waveInReset(IntPtr hwi);

    [DllImport("winmm.dll")]
    private static extern uint waveInUnprepareHeader(IntPtr hwi, ref WAVEHDR pwh, uint cbwh);

    [DllImport("winmm.dll")]
    private static extern uint waveInClose(IntPtr hwi);

    private readonly CancellationTokenSource _cts = new();
    private volatile bool _enabled = true;
    private volatile bool _headsetOnline;
    private volatile bool _softwareMuted;
    private volatile int _inputVolume = 100;
    private volatile bool _hardwareMuted;
    private double _liveLevel;
    private bool _disposed;

    public bool IsHardwareMuted => _hardwareMuted;
    public double LiveLevel => _liveLevel;

    public event Action<bool, double>? MicSignalUpdated;

    public void Start()
    {
        Task.Run(() => MonitorLoop(_cts.Token));
    }

    public void UpdateContext(bool enabled, bool headsetOnline, bool softwareMuted, int inputVolumePercent)
    {
        _enabled = enabled;
        _headsetOnline = headsetOnline;
        _softwareMuted = softwareMuted;
        _inputVolume = inputVolumePercent;

        if (!enabled || !headsetOnline || softwareMuted || inputVolumePercent <= 0)
        {
            bool changed = _hardwareMuted || _liveLevel > 0.001;
            _hardwareMuted = false;
            _liveLevel = 0;
            if (changed)
                MicSignalUpdated?.Invoke(false, 0);
        }
    }

    private void MonitorLoop(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            if (!_enabled || !_headsetOnline || _softwareMuted || _inputVolume <= 0)
            {
                ct.WaitHandle.WaitOne(400);
                continue;
            }

            uint? devId = FindBarracudaWaveInDevice();
            if (!devId.HasValue)
            {
                ct.WaitHandle.WaitOne(1500);
                continue;
            }

            RunCaptureSession(devId.Value, ct);
            ct.WaitHandle.WaitOne(600);
        }
    }

    private void RunCaptureSession(uint deviceId, CancellationToken ct)
    {
        var fmt = new WAVEFORMATEX
        {
            wFormatTag = (ushort)WAVE_FORMAT_PCM,
            nChannels = 1,
            nSamplesPerSec = 16000,
            wBitsPerSample = 16,
            nBlockAlign = 2,
            nAvgBytesPerSec = 32000,
            cbSize = 0
        };

        if (waveInOpen(out IntPtr handle, deviceId, ref fmt, IntPtr.Zero, IntPtr.Zero, 0) != 0 || handle == IntPtr.Zero)
            return;

        // 180 ms tampon (2880 örnek * 2 bayt = 5760 bayt)
        const int bufferBytes = 5760;
        var data = new byte[bufferBytes];
        GCHandle pin = GCHandle.Alloc(data, GCHandleType.Pinned);
        var hdr = new WAVEHDR
        {
            lpData = pin.AddrOfPinnedObject(),
            dwBufferLength = (uint)bufferBytes
        };

        int consecutiveZeroBuffers = 0;
        bool prepared = false;

        try
        {
            if (waveInPrepareHeader(handle, ref hdr, (uint)Marshal.SizeOf<WAVEHDR>()) != 0)
                return;
            prepared = true;

            if (waveInStart(handle) != 0)
                return;

            while (!ct.IsCancellationRequested && _enabled && _headsetOnline && !_softwareMuted && _inputVolume > 0)
            {
                hdr.dwBytesRecorded = 0;
                hdr.dwFlags &= ~WHDR_DONE;

                if (waveInAddBuffer(handle, ref hdr, (uint)Marshal.SizeOf<WAVEHDR>()) != 0)
                    break;

                int waited = 0;
                while ((hdr.dwFlags & WHDR_DONE) == 0 && waited < 450 && !ct.IsCancellationRequested)
                {
                    Thread.Sleep(25);
                    waited += 25;
                }

                if ((hdr.dwFlags & WHDR_DONE) == 0)
                    break;

                if (!_enabled || !_headsetOnline || _softwareMuted || _inputVolume <= 0)
                    break;

                int samples = (int)(hdr.dwBytesRecorded / 2);
                if (samples <= 0) continue;

                int maxAbs = 0;
                int nonZero = 0;
                for (int i = 0; i < samples; i++)
                {
                    short s = BitConverter.ToInt16(data, i * 2);
                    int abs = s == short.MinValue ? 32767 : Math.Abs(s);
                    if (abs > maxAbs) maxAbs = abs;
                    if (abs > 0) nonZero++;
                }

                // Fiziksel mute tuşu basılıyken mikrofon akışı dijital sıfıra düşer;
                // açıkken sessiz odada dahi ADC taban gürültüsü yüzlerce sıfır dışı örnek üretir.
                bool isDigitalSilence = maxAbs <= 2 && nonZero <= 8;
                bool nextHwMuted = _hardwareMuted;

                if (isDigitalSilence)
                {
                    consecutiveZeroBuffers++;
                    if (consecutiveZeroBuffers >= 2)
                        nextHwMuted = true;
                }
                else if (maxAbs >= 4 || nonZero >= 25)
                {
                    consecutiveZeroBuffers = 0;
                    nextHwMuted = false;
                }

                // Logaritmik görsel seviye (0.0 .. 1.0)
                double norm = nextHwMuted ? 0.0 : Math.Clamp(Math.Log10(1.0 + maxAbs / 250.0) / 2.1, 0.0, 1.0);
                bool stateChanged = nextHwMuted != _hardwareMuted;
                bool levelChanged = Math.Abs(norm - _liveLevel) >= 0.03;

                _hardwareMuted = nextHwMuted;
                _liveLevel = norm;

                if (stateChanged || levelChanged)
                    MicSignalUpdated?.Invoke(nextHwMuted, norm);
            }
        }
        catch
        {
            // Cihaz koparsa üst döngüde güvenli yeniden bağlan
        }
        finally
        {
            try { waveInStop(handle); } catch { }
            try { waveInReset(handle); } catch { }
            if (prepared)
            {
                try { waveInUnprepareHeader(handle, ref hdr, (uint)Marshal.SizeOf<WAVEHDR>()); } catch { }
            }
            try { waveInClose(handle); } catch { }
            pin.Free();
        }
    }

    private static uint? FindBarracudaWaveInDevice()
    {
        uint count = waveInGetNumDevs();
        for (uint i = 0; i < count; i++)
        {
            if (waveInGetDevCaps((IntPtr)i, out WAVEINCAPS caps, (uint)Marshal.SizeOf<WAVEINCAPS>()) == 0)
            {
                string name = caps.szPname ?? string.Empty;
                if (name.Contains("Barracuda", StringComparison.OrdinalIgnoreCase))
                    return i;
            }
        }
        return null;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _cts.Cancel();
        _cts.Dispose();
    }
}
