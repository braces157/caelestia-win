//! GPU load and memory from the same Windows counters Task Manager uses.
//! Opened while the dashboard shows them and closed again after it.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};

/// `PDH_FMT_NOCAP100`, missing from the bindings: do not cut single values at 100.
const NO_CAP: u32 = 0x8000;

/// The adapter shown on the Performance page.
#[derive(Clone, Copy)]
pub struct Adapter {
    pub luid: LUID,
    /// Its own memory in bytes, near zero for GPUs that share system memory.
    pub memory: u64,
}

static ADAPTER: OnceLock<Adapter> = OnceLock::new();
static WANTED: AtomicBool = AtomicBool::new(false);
static COUNTERS: Mutex<Option<Counters>> = Mutex::new(None);

pub fn set_adapter(adapter: Adapter) {
    let _ = ADAPTER.set(adapter);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuReading {
    pub load_pct: f32,
    pub memory_used: f64,
    pub memory_total: u64,
}

struct Counters {
    query: PDH_HQUERY,
    load: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
    /// `luid_0x…_0x…`, as it appears in instance names.
    luid: String,
}

// PDH handles may be used from any thread; the mutex keeps use to one at a time.
unsafe impl Send for Counters {}

impl Drop for Counters {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

fn luid_key(luid: LUID) -> String {
    format!("luid_0x{:08x}_0x{:08x}", luid.HighPart, luid.LowPart)
}

impl Counters {
    fn open(adapter: Adapter) -> Option<Self> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counters = Self { query, load: Default::default(), memory: Default::default(), luid: luid_key(adapter.luid) };
            // English names work on every display language.
            let ok = PdhAddEnglishCounterW(query, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut counters.load) == 0
                && PdhAddEnglishCounterW(query, w!("\\GPU Adapter Memory(*)\\Dedicated Usage"), 0, &mut counters.memory) == 0;
            // The first collection only sets the baseline that loads are measured from.
            (ok && PdhCollectQueryData(query) == 0).then_some(counters)
        }
    }

    fn read(&self, counter: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | NO_CAP);
        unsafe {
            let (mut bytes, mut count) = (0u32, 0u32);
            if PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, None) != PDH_MORE_DATA {
                return None;
            }
            // The names follow the items in the same buffer, so its size is in bytes.
            let mut items = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>())];
            if PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, Some(items.as_mut_ptr())) != 0 {
                return None;
            }
            Some(items[..(count as usize).min(items.len())].iter()
                .filter(|item| item.FmtValue.CStatus <= 1) // valid, or valid and new
                .filter_map(|item| Some((item.szName.to_string().ok()?.to_lowercase(), item.FmtValue.Anonymous.doubleValue)))
                .collect())
        }
    }
}

/// The busiest engine of the adapter, each summed over all processes, as in Task Manager.
fn busiest_engine(loads: &[(String, f64)], luid: &str) -> f32 {
    let mut engines: HashMap<&str, f64> = HashMap::new();
    for (name, load) in loads {
        // pid_12_luid_0x…_0x…_phys_0_eng_3_engtype_3d
        let Some(engine) = name.find(luid).map(|at| name[at..].split("_engtype").next().unwrap_or("")) else { continue };
        if load.is_finite() {
            *engines.entry(engine).or_default() += load;
        }
    }
    engines.into_values().fold(0.0, f64::max).clamp(0.0, 100.0) as f32
}

/// Reads the GPU, or `None` when Windows has no counters for it. The first
/// call after `stop` only starts measuring.
pub fn sample() -> Option<GpuReading> {
    let adapter = *ADAPTER.get()?;
    let mut slot = COUNTERS.lock().ok()?;
    let Some(counters) = slot.as_ref() else {
        *slot = Counters::open(adapter);
        return None;
    };
    if unsafe { PdhCollectQueryData(counters.query) } != 0 {
        *slot = None;
        return None;
    }
    let loads = counters.read(counters.load)?;
    let memory_used = counters.read(counters.memory).unwrap_or_default().iter()
        .filter(|(name, _)| name.contains(&counters.luid)).map(|(_, used)| used).sum();
    Some(GpuReading { load_pct: busiest_engine(&loads, &counters.luid), memory_used, memory_total: adapter.memory })
}

pub fn temperature() -> Option<f32> {
    super::temperature::gpu(ADAPTER.get()?.luid)
}

/// Says whether a page that shows the GPU is open. Nothing is measured otherwise.
pub fn want(wanted: bool) {
    WANTED.store(wanted, Ordering::Relaxed);
}

pub fn wanted() -> bool {
    WANTED.load(Ordering::Relaxed)
}

/// Closes the counters until the next `sample`.
pub fn stop() {
    if let Ok(mut slot) = COUNTERS.lock() {
        *slot = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_is_the_busiest_engine_of_the_right_adapter() {
        let luid = luid_key(LUID { LowPart: 0xdce4, HighPart: 0 });
        assert_eq!(luid, "luid_0x00000000_0x0000dce4");
        let at = |pid: u32, adapter: &str, engine: u32, kind: &str, load: f64| {
            (format!("pid_{pid}_luid_0x00000000_{adapter}_phys_0_eng_{engine}_engtype_{kind}"), load)
        };
        let loads = [
            at(1, "0x0000dce4", 0, "3d", 30.0),
            at(2, "0x0000dce4", 0, "3d", 12.5),
            at(1, "0x0000dce4", 1, "videodecode", 40.0),
            at(3, "0x0000dce4", 10, "copy", f64::NAN),
            at(1, "0x000110ac", 0, "3d", 99.0),
        ];
        assert_eq!(busiest_engine(&loads, &luid), 42.5);
        assert_eq!(busiest_engine(&[at(1, "0x0000dce4", 0, "3d", 180.0)], &luid), 100.0);
        assert_eq!(busiest_engine(&[], &luid), 0.0);
    }

    /// Reads this machine's GPU through the real counters.
    #[test]
    #[ignore = "requires a GPU with Windows performance counters"]
    fn live_counters_give_a_reading() {
        use windows::Win32::System::WinRT::*;
        let _queue = unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })
        };
        let gfx = crate::render::compositor::GraphicsEngine::new().unwrap();
        let _ = gfx.adapter_name();
        assert!(sample().is_none(), "the first call only starts measuring");
        std::thread::sleep(std::time::Duration::from_millis(600));
        let started = std::time::Instant::now();
        let reading = sample().expect("a reading");
        println!("{reading:?} in {:?}", started.elapsed());
        assert!((0.0..=100.0).contains(&reading.load_pct));
        assert!(reading.memory_used > 0.0);
        stop();
        assert!(sample().is_none());
    }
}
