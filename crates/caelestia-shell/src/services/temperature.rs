//! Temperatures that can be read without administrator rights.
//!
//! The GPU's comes from the graphics kernel, as in Task Manager. Windows has no
//! such source for the processor: its ACPI thermal zones are often fixed values
//! of the mainboard. So that one is taken from a monitoring tool when one runs.

use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ, MEMORY_BASIC_INFORMATION,
    MEMORY_MAPPED_VIEW_ADDRESS,
};

#[repr(C)]
struct OpenAdapter {
    luid: LUID,
    handle: u32,
}

#[repr(C)]
struct QueryAdapter {
    handle: u32,
    kind: u32,
    data: *mut c_void,
    size: u32,
}

/// `D3DKMT_ADAPTER_PERFDATA`
#[repr(C)]
#[derive(Default)]
struct AdapterPerf {
    physical_adapter: u32,
    memory_hz: u64,
    max_memory_hz: u64,
    max_memory_hz_oc: u64,
    memory_bandwidth: u64,
    pcie_bandwidth: u64,
    fan_rpm: u32,
    power: u32,
    /// Tenths of a degree Celsius.
    temperature: u32,
    power_override: u8,
}

/// `KMTQAITYPE_ADAPTERPERFDATA`
const ADAPTER_PERF_DATA: u32 = 62;

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTOpenAdapterFromLuid(open: *mut OpenAdapter) -> i32;
    fn D3DKMTQueryAdapterInfo(query: *const QueryAdapter) -> i32;
    fn D3DKMTCloseAdapter(handle: *const u32) -> i32;
}

/// A sensor that is missing tends to read zero or something absurd.
fn plausible(celsius: f32) -> Option<f32> {
    (celsius.is_finite() && celsius > 1.0 && celsius < 125.0).then_some(celsius)
}

pub fn gpu(luid: LUID) -> Option<f32> {
    let mut open = OpenAdapter { luid, handle: 0 };
    let mut perf = AdapterPerf::default();
    unsafe {
        if D3DKMTOpenAdapterFromLuid(&mut open) < 0 {
            return None;
        }
        let query = QueryAdapter {
            handle: open.handle,
            kind: ADAPTER_PERF_DATA,
            data: (&mut perf as *mut AdapterPerf).cast(),
            size: size_of::<AdapterPerf>() as u32,
        };
        let status = D3DKMTQueryAdapterInfo(&query);
        D3DKMTCloseAdapter(&open.handle);
        if status < 0 {
            return None;
        }
    }
    plausible(perf.temperature as f32 / 10.0)
}

pub fn cpu() -> Option<f32> {
    shared_memory(w!("MAHMSharedMemory"), afterburner_cpu)
        // Newer versions add to the end of the old layout and use another name.
        .or_else(|| shared_memory(w!("CoreTempMappingObjectEx"), core_temp_cpu))
        .or_else(|| shared_memory(w!("CoreTempMappingObject"), core_temp_cpu))
}

/// Runs `read` on the memory another program shares under `name`.
fn shared_memory(name: PCWSTR, read: impl Fn(&[u8]) -> Option<f32>) -> Option<f32> {
    struct View(HANDLE, MEMORY_MAPPED_VIEW_ADDRESS);
    impl Drop for View {
        fn drop(&mut self) {
            unsafe {
                if !self.1.Value.is_null() {
                    let _ = UnmapViewOfFile(self.1);
                }
                let _ = CloseHandle(self.0);
            }
        }
    }
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ.0, false, name).ok()?;
        let view = View(mapping, MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0));
        if view.1.Value.is_null() {
            return None;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        if VirtualQuery(Some(view.1.Value), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) == 0 {
            return None;
        }
        // The owner keeps writing, so work on a copy.
        let mut copy = vec![0u8; info.RegionSize.min(4 << 20)];
        std::ptr::copy_nonoverlapping(view.1.Value as *const u8, copy.as_mut_ptr(), copy.len());
        read(&copy)
    }
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn f32_at(data: &[u8], at: usize) -> Option<f32> {
    u32_at(data, at).map(f32::from_bits)
}

fn text_at(data: &[u8], at: usize, len: usize) -> Option<&str> {
    let field = data.get(at..at.checked_add(len)?)?;
    std::str::from_utf8(&field[..field.iter().position(|&b| b == 0)?]).ok()
}

/// "CPU temperature" in MSI Afterburner's monitoring data.
fn afterburner_cpu(data: &[u8]) -> Option<f32> {
    const NAME: usize = 260;
    // 'MAHM'; Afterburner overwrites it when it closes.
    if u32_at(data, 0)? != 0x4D41_484D {
        return None;
    }
    let (header, count, size) = (u32_at(data, 8)? as usize, u32_at(data, 12)? as usize, u32_at(data, 16)? as usize);
    for i in 0..count.min(512) {
        let entry = header.checked_add(i.checked_mul(size)?)?;
        if text_at(data, entry, NAME) != Some("CPU temperature") {
            continue;
        }
        let value = f32_at(data, entry + 5 * NAME)?;
        // The unit is "°C" or "°F" in the local code page, so look at its last letter only.
        let unit = data.get(entry + NAME..entry + 2 * NAME)?;
        let fahrenheit = unit.iter().take_while(|&&b| b != 0).last() == Some(&b'F');
        return plausible(if fahrenheit { (value - 32.0) / 1.8 } else { value });
    }
    None
}

/// The hottest core in Core Temp's shared data.
fn core_temp_cpu(data: &[u8]) -> Option<f32> {
    const TJ_MAX: usize = 256 * 4;
    const CORES: usize = TJ_MAX + 128 * 4;
    const TEMPS: usize = CORES + 8;
    const FLAGS: usize = TEMPS + 256 * 4 + 4 * 4 + 100;
    const MAX_CPUS: usize = 128;
    let per_cpu = u32_at(data, CORES)? as usize;
    let cores = per_cpu.saturating_mul((u32_at(data, CORES + 4)? as usize).clamp(1, MAX_CPUS)).min(256);
    let (fahrenheit, below_max) = (*data.get(FLAGS)? != 0, *data.get(FLAGS + 1)? != 0);
    let hottest = (0..cores)
        .filter_map(|i| {
            let t = f32_at(data, TEMPS + i * 4)?;
            // Cores are listed processor by processor, each of which has a limit.
            let limit = u32_at(data, TJ_MAX + i / per_cpu * 4)? as f32;
            Some(if below_max { limit - t } else { t })
        })
        .filter(|t| t.is_finite())
        .fold(f32::MIN, f32::max);
    plausible(if fahrenheit { (hottest - 32.0) / 1.8 } else { hottest })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
        data[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn afterburner(unit: &[u8], value: f32) -> Vec<u8> {
        let (header, size) = (32usize, 1324usize);
        let mut data = vec![0u8; header + 2 * size];
        for (at, v) in [(0, 0x4D41_484Du32), (4, 0x0002_0000), (8, header as u32), (12, 2), (16, size as u32)] {
            put(&mut data, at, &v.to_le_bytes());
        }
        put(&mut data, header, b"GPU temperature");
        put(&mut data, header + 1300, &71f32.to_le_bytes());
        put(&mut data, header + size, b"CPU temperature");
        put(&mut data, header + size + 260, unit);
        put(&mut data, header + size + 1300, &value.to_le_bytes());
        data
    }

    #[test]
    fn afterburner_gives_the_processor_not_the_graphics_card() {
        assert_eq!(afterburner_cpu(&afterburner(b"\xB0C", 54.0)), Some(54.0));
        assert!((afterburner_cpu(&afterburner(b"\xB0F", 131.0)).unwrap() - 55.0).abs() < 0.01);
        assert_eq!(afterburner_cpu(&afterburner(b"\xB0C", f32::MAX)), None, "sensor not available");
        let mut closed = afterburner(b"\xB0C", 54.0);
        put(&mut closed, 0, &0xDEADu32.to_le_bytes());
        assert_eq!(afterburner_cpu(&closed), None);
        // Cut short anywhere, it must not panic.
        let data = afterburner(b"\xB0C", 54.0);
        for len in 0..data.len() {
            let _ = afterburner_cpu(&data[..len]);
        }
    }

    #[test]
    fn core_temp_reports_its_hottest_core() {
        let mut data = vec![0u8; 2700];
        put(&mut data, 1024, &100u32.to_le_bytes());
        put(&mut data, 1536, &2u32.to_le_bytes());
        put(&mut data, 1540, &1u32.to_le_bytes());
        put(&mut data, 1544, &48f32.to_le_bytes());
        put(&mut data, 1548, &61f32.to_le_bytes());
        put(&mut data, 1552, &99f32.to_le_bytes()); // beyond the last core
        assert_eq!(core_temp_cpu(&data), Some(61.0));
        data[1544 + 1024 + 16 + 100 + 1] = 1;
        assert_eq!(core_temp_cpu(&data), Some(52.0), "given as distance to the limit");
        assert_eq!(core_temp_cpu(&data[..1000]), None);
        // Two processors of one core with limits of their own.
        put(&mut data, 1028, &90u32.to_le_bytes());
        put(&mut data, 1536, &1u32.to_le_bytes());
        put(&mut data, 1540, &2u32.to_le_bytes());
        put(&mut data, 1544, &40f32.to_le_bytes());
        put(&mut data, 1548, &20f32.to_le_bytes());
        assert_eq!(core_temp_cpu(&data), Some(70.0));
    }
}
