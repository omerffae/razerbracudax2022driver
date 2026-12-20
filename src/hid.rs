use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

const ERROR_IO_PENDING: u32 = 997;
const WAIT_TIMEOUT: u32 = 0x102;

#[derive(Clone, Debug)]
pub struct HidDeviceInfo {
    pub device_path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub version_number: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_report_len: usize,
    pub output_report_len: usize,
    pub feature_report_len: usize,
    pub product_name: String,
}

impl std::fmt::Display for HidDeviceInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "VID_{:04X}&PID_{:04X} Page=0x{:04X} Usage=0x{:04X} In={} Out={}",
            self.vendor_id,
            self.product_id,
            self.usage_page,
            self.usage,
            self.input_report_len,
            self.output_report_len
        )
    }
}

unsafe fn wide_to_string(ptr: *const u16) -> String {
    let mut len = 0usize;
    while *ptr.add(len) != 0 && len < 1024 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    String::from_utf16_lossy(slice)
}

pub fn enumerate(filter_vid: Option<u16>, filter_pids: Option<&[u16]>) -> Vec<HidDeviceInfo> {
    let mut results = Vec::new();
    unsafe {
        let mut hid_guid: GUID = zeroed();
        HidD_GetHidGuid(&mut hid_guid);
        let info_set = SetupDiGetClassDevsW(
            &hid_guid,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if info_set == 0 || info_set == -1 {
            return results;
        }

        let mut index: u32 = 0;
        let mut if_data: SP_DEVICE_INTERFACE_DATA = zeroed();
        if_data.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;

        let vid_token = filter_vid.map(|v| format!("vid_{:04x}", v));

        while SetupDiEnumDeviceInterfaces(info_set, null(), &hid_guid, index, &mut if_data) != 0 {
            index += 1;
            let mut required: u32 = 0;
            SetupDiGetDeviceInterfaceDetailW(
                info_set,
                &if_data,
                null_mut(),
                0,
                &mut required,
                null_mut(),
            );
            if required == 0 {
                continue;
            }

            let mut detail_buf = vec![0u8; required as usize];
            let cb_size: u32 = if size_of::<usize>() == 8 { 8 } else { 6 };
            *(detail_buf.as_mut_ptr() as *mut u32) = cb_size;
            let ok = SetupDiGetDeviceInterfaceDetailW(
                info_set,
                &if_data,
                detail_buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W,
                required,
                null_mut(),
                null_mut(),
            );
            if ok == 0 {
                continue;
            }

            let path_ptr = detail_buf.as_ptr().add(4) as *const u16;
            let path = wide_to_string(path_ptr);
            if path.is_empty() {
                continue;
            }
            if let Some(tok) = &vid_token {
                if !path.to_lowercase().contains(tok) {
                    continue;
                }
            }

            let handle = CreateFileW(
                path_ptr,
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                continue;
            }

            let mut attr: HIDD_ATTRIBUTES = zeroed();
            attr.Size = size_of::<HIDD_ATTRIBUTES>() as u32;
            if HidD_GetAttributes(handle, &mut attr) == 0 {
                CloseHandle(handle);
                continue;
            }
            if let Some(v) = filter_vid {
                if attr.VendorID != v {
                    CloseHandle(handle);
                    continue;
                }
            }
            if let Some(pids) = filter_pids {
                if !pids.contains(&attr.ProductID) {
                    CloseHandle(handle);
                    continue;
                }
            }

            let mut usage_page: u16 = 0;
            let mut usage: u16 = 0;
            let mut in_len = 0usize;
            let mut out_len = 0usize;
            let mut feat_len = 0usize;
            let mut preparsed: isize = 0;
            if HidD_GetPreparsedData(handle, &mut preparsed) != 0 {
                let mut caps: HIDP_CAPS = zeroed();
                if HidP_GetCaps(preparsed, &mut caps) >= 0 {
                    usage_page = caps.UsagePage;
                    usage = caps.Usage;
                    in_len = caps.InputReportByteLength as usize;
                    out_len = caps.OutputReportByteLength as usize;
                    feat_len = caps.FeatureReportByteLength as usize;
                }
                HidD_FreePreparsedData(preparsed);
            }

            let mut name_buf = [0u16; 128];
            let product_name = if HidD_GetProductString(
                handle,
                name_buf.as_mut_ptr() as *mut _,
                (name_buf.len() * 2) as u32,
            ) != 0
            {
                wide_to_string(name_buf.as_ptr()).trim().to_string()
            } else {
                String::new()
            };

            CloseHandle(handle);

            results.push(HidDeviceInfo {
                device_path: path,
                vendor_id: attr.VendorID,
                product_id: attr.ProductID,
                version_number: attr.VersionNumber,
                usage_page,
                usage,
                input_report_len: in_len,
                output_report_len: out_len,
                feature_report_len: feat_len,
                product_name,
            });
        }

        SetupDiDestroyDeviceInfoList(info_set);
    }
    results
}

pub struct HidSession {
    handle: HANDLE,
    read_event: HANDLE,
    write_event: HANDLE,
    pub info: HidDeviceInfo,
}

unsafe impl Send for HidSession {}

impl HidSession {
    pub fn open(info: HidDeviceInfo, read_only: bool) -> io::Result<Self> {
        let access = if read_only {
            GENERIC_READ
        } else {
            GENERIC_READ | GENERIC_WRITE
        };
        let wide: Vec<u16> = info
            .device_path
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let handle = CreateFileW(
                wide.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            );
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::from_raw_os_error(GetLastError() as i32));
            }
            HidD_SetNumInputBuffers(handle, 64);
            let read_event = CreateEventW(null(), 0, 0, null());
            let write_event = CreateEventW(null(), 0, 0, null());
            Ok(Self {
                handle,
                read_event,
                write_event,
                info,
            })
        }
    }

    pub fn flush(&self) {
        unsafe {
            HidD_FlushQueue(self.handle);
        }
    }

    pub fn write(&self, payload: &[u8], timeout_ms: u32) -> bool {
        let len = if self.info.output_report_len > 0 {
            self.info.output_report_len
        } else {
            64
        };
        let mut buffer = vec![0u8; len];
        let n = payload.len().min(len);
        buffer[..n].copy_from_slice(&payload[..n]);
        unsafe {
            ResetEvent(self.write_event);
            let mut ov: OVERLAPPED = zeroed();
            ov.Anonymous.Anonymous.Offset = 0;
            ov.Anonymous.Anonymous.OffsetHigh = 0;
            ov.hEvent = self.write_event;
            let mut written: u32 = 0;
            let ok = WriteFile(
                self.handle,
                buffer.as_ptr() as *const _,
                len as u32,
                &mut written,
                &mut ov,
            );
            if ok == 0 {
                let err = GetLastError();
                if err != ERROR_IO_PENDING {
                    return false;
                }
                let w = WaitForSingleObject(self.write_event, timeout_ms.max(1));
                if w != WAIT_OBJECT_0 {
                    CancelIoEx(self.handle, &ov);
                    let mut dummy: u32 = 0;
                    GetOverlappedResult(self.handle, &ov, &mut dummy, 1);
                    return false;
                }
                if GetOverlappedResult(self.handle, &ov, &mut written, 0) == 0 {
                    return false;
                }
            }
            true
        }
    }

    pub fn read(&self, timeout_ms: u32) -> Option<Vec<u8>> {
        self.read_checked(timeout_ms).ok().flatten()
    }

    /// Ok(None) = timeout; Err = device I/O error.
    pub fn read_checked(&self, timeout_ms: u32) -> Result<Option<Vec<u8>>, u32> {
        let len = if self.info.input_report_len > 0 {
            self.info.input_report_len
        } else {
            64
        };
        let mut buffer = vec![0u8; len];
        unsafe {
            ResetEvent(self.read_event);
            let mut ov: OVERLAPPED = zeroed();
            ov.Anonymous.Anonymous.Offset = 0;
            ov.Anonymous.Anonymous.OffsetHigh = 0;
            ov.hEvent = self.read_event;
            let mut read_bytes: u32 = 0;
            let ok = ReadFile(
                self.handle,
                buffer.as_mut_ptr() as *mut _,
                len as u32,
                &mut read_bytes,
                &mut ov,
            );
            if ok == 0 {
                let err = GetLastError();
                if err != ERROR_IO_PENDING {
                    return Err(err);
                }
                let w = WaitForSingleObject(self.read_event, timeout_ms.max(1));
                if w != WAIT_OBJECT_0 {
                    CancelIoEx(self.handle, &ov);
                    let mut dummy: u32 = 0;
                    GetOverlappedResult(self.handle, &ov, &mut dummy, 1);
                    return Ok(None);
                }
                if GetOverlappedResult(self.handle, &ov, &mut read_bytes, 0) == 0 {
                    return Err(GetLastError());
                }
            }
            if read_bytes == 0 {
                return Ok(None);
            }
            buffer.truncate(read_bytes as usize);
            Ok(Some(buffer))
        }
    }

    pub fn get_input_report(&self, report_id: u8) -> Option<Vec<u8>> {
        let len = if self.info.input_report_len > 0 {
            self.info.input_report_len
        } else {
            64
        };
        let mut buffer = vec![0u8; len];
        buffer[0] = report_id;
        unsafe {
            if HidD_GetInputReport(self.handle, buffer.as_mut_ptr() as *mut _, len as u32) != 0 {
                Some(buffer)
            } else {
                None
            }
        }
    }
}

impl Drop for HidSession {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
            CloseHandle(self.read_event);
            CloseHandle(self.write_event);
        }
    }
}
