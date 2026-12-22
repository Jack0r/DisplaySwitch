//! Access to the Windows CCD API (Connecting and Configuring Displays).
//!
//! The structures are declared here instead of being taken from `windows-sys`: the unions and
//! bit fields there are awkward to use, and the memory layout has been fixed since Windows 7.
//! We deliberately query without `QDC_VIRTUAL_MODE_AWARE` so that `mode_info_idx` stays a plain
//! index.

use std::mem::size_of;

pub const QDC_ALL_PATHS: u32 = 0x1;
pub const QDC_ONLY_ACTIVE_PATHS: u32 = 0x2;

pub const SDC_USE_SUPPLIED_DISPLAY_CONFIG: u32 = 0x20;
pub const SDC_VALIDATE: u32 = 0x40;
pub const SDC_APPLY: u32 = 0x80;
pub const SDC_SAVE_TO_DATABASE: u32 = 0x200;
pub const SDC_ALLOW_CHANGES: u32 = 0x400;

pub const PATH_ACTIVE: u32 = 0x1;
pub const MODE_IDX_INVALID: u32 = 0xFFFF_FFFF;

pub const MODE_SOURCE: u32 = 1;
pub const MODE_TARGET: u32 = 2;

const ERROR_SUCCESS: i32 = 0;
const ERROR_INSUFFICIENT_BUFFER: i32 = 122;

const DEVICE_INFO_GET_SOURCE_NAME: u32 = 1;
const DEVICE_INFO_GET_TARGET_NAME: u32 = 2;
const DEVICE_INFO_GET_TARGET_PREFERRED_MODE: u32 = 3;
const DEVICE_INFO_GET_ADAPTER_NAME: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct Luid {
    pub low: u32,
    pub high: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Rational {
    pub num: u32,
    pub den: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct PathSourceInfo {
    pub adapter_id: Luid,
    pub id: u32,
    pub mode_info_idx: u32,
    pub status_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct PathTargetInfo {
    pub adapter_id: Luid,
    pub id: u32,
    pub mode_info_idx: u32,
    pub output_technology: u32,
    pub rotation: u32,
    pub scaling: u32,
    pub refresh_rate: Rational,
    pub scan_line_ordering: u32,
    pub target_available: i32,
    pub status_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct PathInfo {
    pub source: PathSourceInfo,
    pub target: PathTargetInfo,
    pub flags: u32,
}

/// DISPLAYCONFIG_VIDEO_SIGNAL_INFO (content of a target mode).
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct VideoSignalInfo {
    pub pixel_rate: u64,
    pub h_sync_freq: Rational,
    pub v_sync_freq: Rational,
    pub active_cx: u32,
    pub active_cy: u32,
    pub total_cx: u32,
    pub total_cy: u32,
    pub video_standard: u32,
    pub scan_line_ordering: u32,
}

/// DISPLAYCONFIG_SOURCE_MODE (content of a source mode): resolution and desktop position.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct SourceMode {
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub x: i32,
    pub y: i32,
}

/// DISPLAYCONFIG_MODE_INFO. The union (target, source or desktop mode) is 48 bytes in size
/// and 8-byte aligned; access it through the methods below.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct ModeInfo {
    pub info_type: u32,
    pub id: u32,
    pub adapter_id: Luid,
    data: [u64; 6],
}

impl ModeInfo {
    pub fn source(id: u32, adapter_id: Luid, mode: SourceMode) -> Self {
        let mut m = ModeInfo { info_type: MODE_SOURCE, id, adapter_id, data: [0; 6] };
        // SAFETY: SourceMode (20 bytes, alignment 4) fits into the 48-byte union.
        unsafe { (m.data.as_mut_ptr() as *mut SourceMode).write(mode) };
        m
    }

    pub fn target(id: u32, adapter_id: Luid, signal: VideoSignalInfo) -> Self {
        let mut m = ModeInfo { info_type: MODE_TARGET, id, adapter_id, data: [0; 6] };
        // SAFETY: VideoSignalInfo is exactly 48 bytes in size, alignment 8.
        unsafe { (m.data.as_mut_ptr() as *mut VideoSignalInfo).write(signal) };
        m
    }

    pub fn as_source(&self) -> Option<SourceMode> {
        (self.info_type == MODE_SOURCE)
            .then(|| unsafe { (self.data.as_ptr() as *const SourceMode).read() })
    }

    pub fn as_target(&self) -> Option<VideoSignalInfo> {
        (self.info_type == MODE_TARGET)
            .then(|| unsafe { (self.data.as_ptr() as *const VideoSignalInfo).read() })
    }
}

const _: () = assert!(size_of::<PathInfo>() == 72);
const _: () = assert!(size_of::<ModeInfo>() == 64);
const _: () = assert!(size_of::<VideoSignalInfo>() == 48);
const _: () = assert!(size_of::<SourceMode>() == 20);
const _: () = assert!(size_of::<DeviceInfoHeader>() == 20);
const _: () = assert!(size_of::<TargetDeviceName>() == 420);
const _: () = assert!(size_of::<AdapterName>() == 276);
const _: () = assert!(size_of::<SourceDeviceName>() == 84);
const _: () = assert!(size_of::<TargetPreferredMode>() == 80);

const TARGET_FLAG_EDID_IDS_VALID: u32 = 0x4;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DeviceInfoHeader {
    info_type: u32,
    size: u32,
    adapter_id: Luid,
    id: u32,
}

#[repr(C)]
struct TargetDeviceName {
    header: DeviceInfoHeader,
    flags: u32,
    output_technology: u32,
    edid_manufacture_id: u16,
    edid_product_code_id: u16,
    connector_instance: u32,
    monitor_friendly_device_name: [u16; 64],
    monitor_device_path: [u16; 128],
}

#[repr(C)]
struct AdapterName {
    header: DeviceInfoHeader,
    adapter_device_path: [u16; 128],
}

#[repr(C)]
struct SourceDeviceName {
    header: DeviceInfoHeader,
    gdi_device_name: [u16; 32],
}

#[repr(C)]
struct TargetPreferredMode {
    header: DeviceInfoHeader,
    width: u32,
    height: u32,
    signal: VideoSignalInfo,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDisplayConfigBufferSizes(flags: u32, num_path: *mut u32, num_mode: *mut u32) -> i32;
    fn QueryDisplayConfig(
        flags: u32,
        num_path: *mut u32,
        paths: *mut PathInfo,
        num_mode: *mut u32,
        modes: *mut ModeInfo,
        topology: *mut u32,
    ) -> i32;
    fn SetDisplayConfig(
        num_path: u32,
        paths: *const PathInfo,
        num_mode: u32,
        modes: *const ModeInfo,
        flags: u32,
    ) -> i32;
    fn DisplayConfigGetDeviceInfo(packet: *mut DeviceInfoHeader) -> i32;
}

/// Raw configuration as Windows returns it and accepts it back.
#[derive(Clone, Debug, Default)]
pub struct RawConfig {
    pub paths: Vec<PathInfo>,
    pub modes: Vec<ModeInfo>,
}

pub fn query(flags: u32) -> Result<RawConfig, String> {
    // The sizes can change between the two calls (display plugged in): Windows then reports
    // ERROR_INSUFFICIENT_BUFFER and we ask again.
    for _ in 0..5 {
        let (mut np, mut nm) = (0u32, 0u32);
        let rc = unsafe { GetDisplayConfigBufferSizes(flags, &mut np, &mut nm) };
        if rc != ERROR_SUCCESS {
            return Err(format!("GetDisplayConfigBufferSizes failed ({})", describe_error(rc)));
        }
        let mut paths = vec![PathInfo::default(); np as usize];
        let mut modes = vec![ModeInfo::default(); nm as usize];
        let rc = unsafe {
            QueryDisplayConfig(
                flags,
                &mut np,
                paths.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if rc == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("QueryDisplayConfig failed ({})", describe_error(rc)));
        }
        paths.truncate(np as usize);
        modes.truncate(nm as usize);
        return Ok(RawConfig { paths, modes });
    }
    Err("QueryDisplayConfig: the configuration kept changing".into())
}

/// Returns the Windows error code (0 = success).
pub fn set(paths: &[PathInfo], modes: &[ModeInfo], flags: u32) -> i32 {
    let modes_ptr = if modes.is_empty() { std::ptr::null() } else { modes.as_ptr() };
    unsafe { SetDisplayConfig(paths.len() as u32, paths.as_ptr(), modes.len() as u32, modes_ptr, flags) }
}

pub fn describe_error(code: i32) -> String {
    let text = match code {
        5 => "access denied – e.g. locked screen or remote session",
        31 => "the driver could not set the configuration",
        50 => "not supported by the driver",
        87 => "invalid configuration",
        1610 => "the configuration does not fit the current hardware",
        _ => "unknown error",
    };
    format!("error {code}: {text}")
}

/// Fixed properties of a connected display by which it is recognized later.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetName {
    pub friendly_name: String,
    pub device_path: String,
    pub edid_manufacturer: u16,
    pub edid_product: u16,
    pub connector_instance: u32,
    pub output_technology: u32,
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn target_name(adapter_id: Luid, target_id: u32) -> Option<TargetName> {
    let mut packet = TargetDeviceName {
        header: DeviceInfoHeader {
            info_type: DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<TargetDeviceName>() as u32,
            adapter_id,
            id: target_id,
        },
        flags: 0,
        output_technology: 0,
        edid_manufacture_id: 0,
        edid_product_code_id: 0,
        connector_instance: 0,
        monitor_friendly_device_name: [0; 64],
        monitor_device_path: [0; 128],
    };
    // Derive the pointer from the whole packet, not from `header`: Windows writes the whole packet.
    let rc = unsafe { DisplayConfigGetDeviceInfo((&mut packet as *mut TargetDeviceName).cast()) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    // Without edidIdsValid, manufacturer/product are meaningless per the docs: treat as “no EDID”.
    let edid_valid = packet.flags & TARGET_FLAG_EDID_IDS_VALID != 0;
    Some(TargetName {
        friendly_name: wide_to_string(&packet.monitor_friendly_device_name),
        device_path: wide_to_string(&packet.monitor_device_path),
        edid_manufacturer: if edid_valid { packet.edid_manufacture_id } else { 0 },
        edid_product: if edid_valid { packet.edid_product_code_id } else { 0 },
        connector_instance: packet.connector_instance,
        output_technology: packet.output_technology,
    })
}

pub fn adapter_path(adapter_id: Luid) -> Option<String> {
    let mut packet = AdapterName {
        header: DeviceInfoHeader {
            info_type: DEVICE_INFO_GET_ADAPTER_NAME,
            size: size_of::<AdapterName>() as u32,
            adapter_id,
            id: 0,
        },
        adapter_device_path: [0; 128],
    };
    let rc = unsafe { DisplayConfigGetDeviceInfo((&mut packet as *mut AdapterName).cast()) };
    (rc == ERROR_SUCCESS).then(|| wide_to_string(&packet.adapter_device_path))
}

/// GDI name of an active source (e.g. `\\.\DISPLAY1`), null-terminated for EnumDisplaySettings.
pub fn source_gdi_name(adapter_id: Luid, source_id: u32) -> Option<[u16; 32]> {
    let mut packet = SourceDeviceName {
        header: DeviceInfoHeader {
            info_type: DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<SourceDeviceName>() as u32,
            adapter_id,
            id: source_id,
        },
        gdi_device_name: [0; 32],
    };
    let rc = unsafe { DisplayConfigGetDeviceInfo((&mut packet as *mut SourceDeviceName).cast()) };
    (rc == ERROR_SUCCESS).then_some(packet.gdi_device_name)
}

/// Preferred mode reported by the display (width, height, rate); also for displays that are off.
pub fn preferred_mode(adapter_id: Luid, target_id: u32) -> Option<(u32, u32, Rational)> {
    let mut packet = TargetPreferredMode {
        header: DeviceInfoHeader {
            info_type: DEVICE_INFO_GET_TARGET_PREFERRED_MODE,
            size: size_of::<TargetPreferredMode>() as u32,
            adapter_id,
            id: target_id,
        },
        width: 0,
        height: 0,
        signal: VideoSignalInfo::default(),
    };
    let rc = unsafe { DisplayConfigGetDeviceInfo((&mut packet as *mut TargetPreferredMode).cast()) };
    (rc == ERROR_SUCCESS && packet.width != 0 && packet.height != 0)
        .then_some((packet.width, packet.height, packet.signal.v_sync_freq))
}

/// Readable name of the connector (DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY).
pub fn output_technology_name(tech: u32) -> &'static str {
    match tech {
        0 => "VGA",
        4 => "DVI",
        5 => "HDMI",
        6 => "LVDS",
        10 => "DisplayPort",
        11 => "DisplayPort (embedded)",
        12 => "UDI",
        13 => "UDI (embedded)",
        15 => "Miracast",
        16 => "Indirect (wired)",
        17 => "Indirect (virtual)",
        18 => "DisplayPort over USB",
        0x8000_0000 => "internal",
        _ => "other connector",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_union_round_trip() {
        let luid = Luid { low: 7, high: -1 };
        let src = SourceMode { width: 2560, height: 1080, pixel_format: 4, x: -2560, y: 10 };
        let m = ModeInfo::source(3, luid, src);
        assert_eq!((m.info_type, m.id, m.adapter_id), (MODE_SOURCE, 3, luid));
        assert_eq!(m.as_source(), Some(src));
        assert_eq!(m.as_target(), None, "a source mode is not a target mode");

        let sig = VideoSignalInfo { pixel_rate: 594_000_000, active_cx: 3840, active_cy: 2160, ..Default::default() };
        let t = ModeInfo::target(9, luid, sig);
        assert_eq!(t.as_target(), Some(sig));
        assert_eq!(t.as_source(), None);
    }
}
