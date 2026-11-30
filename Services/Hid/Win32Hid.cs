using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Microsoft.Win32.SafeHandles;

namespace RazerBarracudaXDriver.Services.Hid;

public sealed class HidDeviceInfo
{
    public string DevicePath { get; init; } = string.Empty;
    public ushort VendorId { get; init; }
    public ushort ProductId { get; init; }
    public ushort VersionNumber { get; init; }
    public ushort UsagePage { get; init; }
    public ushort Usage { get; init; }
    public int InputReportByteLength { get; init; }
    public int OutputReportByteLength { get; init; }
    public int FeatureReportByteLength { get; init; }
    public string ProductName { get; init; } = string.Empty;

    public override string ToString() =>
        $"VID_{VendorId:X4}&PID_{ProductId:X4} Page=0x{UsagePage:X4} Usage=0x{Usage:X4} In={InputReportByteLength} Out={OutputReportByteLength}";
}

public static class Win32Hid
{
    private const uint DIGCF_PRESENT = 0x00000002;
    private const uint DIGCF_DEVICEINTERFACE = 0x00000010;
    private const uint GENERIC_READ = 0x80000000;
    private const uint GENERIC_WRITE = 0x40000000;
    private const uint FILE_SHARE_READ = 0x00000001;
    private const uint FILE_SHARE_WRITE = 0x00000002;
    private const uint OPEN_EXISTING = 3;
    private const uint FILE_FLAG_OVERLAPPED = 0x40000000;

    [StructLayout(LayoutKind.Sequential)]
    private struct SP_DEVICE_INTERFACE_DATA
    {
        public uint cbSize;
        public Guid InterfaceClassGuid;
        public uint Flags;
        public IntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HIDD_ATTRIBUTES
    {
        public uint Size;
        public ushort VendorID;
        public ushort ProductID;
        public ushort VersionNumber;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HIDP_CAPS
    {
        public ushort Usage;
        public ushort UsagePage;
        public ushort InputReportByteLength;
        public ushort OutputReportByteLength;
        public ushort FeatureReportByteLength;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 17)]
        public ushort[] Reserved;
        public ushort NumberLinkCollectionNodes;
        public ushort NumberInputButtonCaps;
        public ushort NumberInputValueCaps;
        public ushort NumberInputDataIndices;
        public ushort NumberOutputButtonCaps;
        public ushort NumberOutputValueCaps;
        public ushort NumberOutputDataIndices;
        public ushort NumberFeatureButtonCaps;
        public ushort NumberFeatureValueCaps;
        public ushort NumberFeatureDataIndices;
    }

    [DllImport("hid.dll", SetLastError = true)]
    private static extern void HidD_GetHidGuid(out Guid hidGuid);

    [DllImport("setupapi.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr SetupDiGetClassDevs(ref Guid classGuid, IntPtr enumerator, IntPtr hwndParent, uint flags);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern bool SetupDiEnumDeviceInterfaces(
        IntPtr deviceInfoSet, IntPtr deviceInfoData, ref Guid interfaceClassGuid,
        uint memberIndex, ref SP_DEVICE_INTERFACE_DATA deviceInterfaceData);

    [DllImport("setupapi.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern bool SetupDiGetDeviceInterfaceDetail(
        IntPtr deviceInfoSet, ref SP_DEVICE_INTERFACE_DATA deviceInterfaceData,
        IntPtr deviceInterfaceDetailData, uint deviceInterfaceDetailDataSize,
        out uint requiredSize, IntPtr deviceInfoData);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern bool SetupDiDestroyDeviceInfoList(IntPtr deviceInfoSet);

    [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    internal static extern SafeFileHandle CreateFile(
        string lpFileName, uint dwDesiredAccess, uint dwShareMode,
        IntPtr lpSecurityAttributes, uint dwCreationDisposition,
        uint dwFlagsAndAttributes, IntPtr hTemplateFile);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetAttributes(SafeFileHandle hidDeviceObject, ref HIDD_ATTRIBUTES attributes);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetPreparsedData(SafeFileHandle hidDeviceObject, out IntPtr preparsedData);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_FreePreparsedData(IntPtr preparsedData);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern int HidP_GetCaps(IntPtr preparsedData, out HIDP_CAPS capabilities);

    [DllImport("hid.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool HidD_GetProductString(SafeFileHandle hidDeviceObject, StringBuilder buffer, uint bufferLength);

    [DllImport("hid.dll", SetLastError = true)]
    internal static extern bool HidD_GetInputReport(SafeFileHandle hidDeviceObject, byte[] reportBuffer, uint reportBufferLength);

    [DllImport("hid.dll", SetLastError = true)]
    internal static extern bool HidD_FlushQueue(SafeFileHandle hidDeviceObject);

    [DllImport("hid.dll", SetLastError = true)]
    internal static extern bool HidD_SetNumInputBuffers(SafeFileHandle hidDeviceObject, uint numberBuffers);

    [DllImport("kernel32.dll", SetLastError = true)]
    internal static extern bool ReadFile(
        SafeFileHandle hFile, IntPtr lpBuffer, uint nNumberOfBytesToRead,
        out uint lpNumberOfBytesRead, ref NativeOverlapped lpOverlapped);

    [DllImport("kernel32.dll", SetLastError = true)]
    internal static extern bool WriteFile(
        SafeFileHandle hFile, IntPtr lpBuffer, uint nNumberOfBytesToWrite,
        out uint lpNumberOfBytesWritten, ref NativeOverlapped lpOverlapped);

    [DllImport("kernel32.dll", SetLastError = true)]
    internal static extern bool GetOverlappedResult(
        SafeFileHandle hFile, ref NativeOverlapped lpOverlapped,
        out uint lpNumberOfBytesTransferred, bool bWait);

    [DllImport("kernel32.dll", SetLastError = true)]
    internal static extern bool CancelIoEx(SafeFileHandle hFile, ref NativeOverlapped lpOverlapped);

    public static List<HidDeviceInfo> Enumerate(ushort? filterVid = null, HashSet<ushort>? filterPids = null)
    {
        var results = new List<HidDeviceInfo>();
        HidD_GetHidGuid(out Guid hidGuid);
        IntPtr infoSet = SetupDiGetClassDevs(ref hidGuid, IntPtr.Zero, IntPtr.Zero, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if (infoSet == IntPtr.Zero || infoSet == new IntPtr(-1))
            return results;

        try
        {
            uint index = 0;
            var ifData = new SP_DEVICE_INTERFACE_DATA
            {
                cbSize = (uint)Marshal.SizeOf<SP_DEVICE_INTERFACE_DATA>()
            };

            string? vidToken = filterVid.HasValue ? $"vid_{filterVid.Value:x4}" : null;

            while (SetupDiEnumDeviceInterfaces(infoSet, IntPtr.Zero, ref hidGuid, index++, ref ifData))
            {
                SetupDiGetDeviceInterfaceDetail(infoSet, ref ifData, IntPtr.Zero, 0, out uint reqSize, IntPtr.Zero);
                if (reqSize == 0) continue;

                IntPtr detailBuf = Marshal.AllocHGlobal((int)reqSize);
                try
                {
                    Marshal.WriteInt32(detailBuf, IntPtr.Size == 8 ? 8 : 6);
                    if (!SetupDiGetDeviceInterfaceDetail(infoSet, ref ifData, detailBuf, reqSize, out _, IntPtr.Zero))
                        continue;

                    string? path = Marshal.PtrToStringAuto(IntPtr.Add(detailBuf, 4));
                    if (string.IsNullOrEmpty(path)) continue;

                    if (vidToken != null && path.IndexOf(vidToken, StringComparison.OrdinalIgnoreCase) < 0)
                        continue;

                    using SafeFileHandle handle = CreateFile(
                        path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE,
                        IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);

                    if (handle.IsInvalid) continue;

                    var attr = new HIDD_ATTRIBUTES { Size = (uint)Marshal.SizeOf<HIDD_ATTRIBUTES>() };
                    if (!HidD_GetAttributes(handle, ref attr)) continue;

                    if (filterVid.HasValue && attr.VendorID != filterVid.Value) continue;
                    if (filterPids != null && !filterPids.Contains(attr.ProductID)) continue;

                    ushort usagePage = 0, usage = 0;
                    int inLen = 0, outLen = 0, featLen = 0;
                    if (HidD_GetPreparsedData(handle, out IntPtr preparsed))
                    {
                        try
                        {
                            if (HidP_GetCaps(preparsed, out HIDP_CAPS caps) >= 0)
                            {
                                usagePage = caps.UsagePage;
                                usage = caps.Usage;
                                inLen = caps.InputReportByteLength;
                                outLen = caps.OutputReportByteLength;
                                featLen = caps.FeatureReportByteLength;
                            }
                        }
                        finally
                        {
                            HidD_FreePreparsedData(preparsed);
                        }
                    }

                    var sb = new StringBuilder(128);
                    string productName = HidD_GetProductString(handle, sb, (uint)(sb.Capacity * 2))
                        ? sb.ToString().Trim()
                        : string.Empty;

                    results.Add(new HidDeviceInfo
                    {
                        DevicePath = path,
                        VendorId = attr.VendorID,
                        ProductId = attr.ProductID,
                        VersionNumber = attr.VersionNumber,
                        UsagePage = usagePage,
                        Usage = usage,
                        InputReportByteLength = inLen,
                        OutputReportByteLength = outLen,
                        FeatureReportByteLength = featLen,
                        ProductName = productName
                    });
                }
                finally
                {
                    Marshal.FreeHGlobal(detailBuf);
                }
            }
        }
        finally
        {
            SetupDiDestroyDeviceInfoList(infoSet);
        }

        return results;
    }

    internal static SafeFileHandle OpenDevice(string path, bool readOnly)
    {
        uint access = readOnly ? GENERIC_READ : (GENERIC_READ | GENERIC_WRITE);
        SafeFileHandle handle = CreateFile(
            path, access, FILE_SHARE_READ | FILE_SHARE_WRITE,
            IntPtr.Zero, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, IntPtr.Zero);

        if (handle.IsInvalid)
        {
            int err = Marshal.GetLastWin32Error();
            handle.Dispose();
            throw new IOException($"HID cihazı açılamadı (Win32 hata {err}).", err);
        }

        HidD_SetNumInputBuffers(handle, 64);
        return handle;
    }
}

public sealed class HidDeviceSession : IDisposable
{
    private const int ERROR_IO_PENDING = 997;

    private readonly SafeFileHandle _handle;
    private readonly ManualResetEvent _readEvent = new(false);
    private readonly ManualResetEvent _writeEvent = new(false);
    private bool _disposed;

    public HidDeviceInfo Info { get; }

    public HidDeviceSession(HidDeviceInfo info, bool readOnly = false)
    {
        Info = info;
        _handle = Win32Hid.OpenDevice(info.DevicePath, readOnly);
    }

    public void Flush()
    {
        if (!_disposed && !_handle.IsInvalid)
            Win32Hid.HidD_FlushQueue(_handle);
    }

    public bool Write(byte[] payload, int timeoutMs = 800, CancellationToken ct = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);

        int len = Info.OutputReportByteLength > 0 ? Info.OutputReportByteLength : 64;
        var buffer = new byte[len];
        Array.Copy(payload, 0, buffer, 0, Math.Min(payload.Length, len));

        _writeEvent.Reset();
        var overlapped = new NativeOverlapped
        {
            EventHandle = _writeEvent.SafeWaitHandle.DangerousGetHandle()
        };

        GCHandle pin = GCHandle.Alloc(buffer, GCHandleType.Pinned);
        try
        {
            bool ok = Win32Hid.WriteFile(_handle, pin.AddrOfPinnedObject(), (uint)len, out _, ref overlapped);
            if (!ok)
            {
                int err = Marshal.GetLastWin32Error();
                if (err != ERROR_IO_PENDING)
                    throw new IOException($"HID yazma hatası (Win32 {err}).", err);

                int waitResult = WaitWithCancel(_writeEvent, timeoutMs, ct);
                if (waitResult != 0)
                {
                    Win32Hid.CancelIoEx(_handle, ref overlapped);
                    Win32Hid.GetOverlappedResult(_handle, ref overlapped, out _, true);
                    return false;
                }

                if (!Win32Hid.GetOverlappedResult(_handle, ref overlapped, out _, false))
                {
                    int ovErr = Marshal.GetLastWin32Error();
                    throw new IOException($"HID yazma tamamlanamadı (Win32 {ovErr}).", ovErr);
                }
            }
            return true;
        }
        finally
        {
            pin.Free();
        }
    }

    public byte[]? Read(int timeoutMs = 800, CancellationToken ct = default)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);

        int len = Info.InputReportByteLength > 0 ? Info.InputReportByteLength : 64;
        var buffer = new byte[len];

        _readEvent.Reset();
        var overlapped = new NativeOverlapped
        {
            EventHandle = _readEvent.SafeWaitHandle.DangerousGetHandle()
        };

        GCHandle pin = GCHandle.Alloc(buffer, GCHandleType.Pinned);
        try
        {
            bool ok = Win32Hid.ReadFile(_handle, pin.AddrOfPinnedObject(), (uint)len, out uint bytesRead, ref overlapped);
            if (!ok)
            {
                int err = Marshal.GetLastWin32Error();
                if (err != ERROR_IO_PENDING)
                    throw new IOException($"HID okuma hatası (Win32 {err}).", err);

                int waitResult = WaitWithCancel(_readEvent, timeoutMs, ct);
                if (waitResult != 0)
                {
                    Win32Hid.CancelIoEx(_handle, ref overlapped);
                    Win32Hid.GetOverlappedResult(_handle, ref overlapped, out _, true);
                    return null;
                }

                if (!Win32Hid.GetOverlappedResult(_handle, ref overlapped, out bytesRead, false))
                {
                    int ovErr = Marshal.GetLastWin32Error();
                    throw new IOException($"HID okuma tamamlanamadı (Win32 {ovErr}).", ovErr);
                }
            }

            if (bytesRead == 0) return null;
            if (bytesRead < len)
            {
                var trimmed = new byte[bytesRead];
                Array.Copy(buffer, trimmed, bytesRead);
                return trimmed;
            }
            return buffer;
        }
        finally
        {
            pin.Free();
        }
    }

    public byte[]? GetInputReport(byte reportId)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        int len = Info.InputReportByteLength > 0 ? Info.InputReportByteLength : 64;
        var buffer = new byte[len];
        buffer[0] = reportId;
        return Win32Hid.HidD_GetInputReport(_handle, buffer, (uint)len) ? buffer : null;
    }

    private static int WaitWithCancel(ManualResetEvent ioEvent, int timeoutMs, CancellationToken ct)
    {
        if (!ct.CanBeCanceled)
            return ioEvent.WaitOne(Math.Max(1, timeoutMs)) ? 0 : WaitHandle.WaitTimeout;

        return WaitHandle.WaitAny([ioEvent, ct.WaitHandle], Math.Max(1, timeoutMs));
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _handle.Dispose();
        _readEvent.Dispose();
        _writeEvent.Dispose();
    }
}
