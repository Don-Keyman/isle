//! CPU, memory, GPU and network throughput, once a second. Emits SysEvent::Stats.

use super::network::interfaces;
use super::privacy::Key;
use crate::provider::{Provider, Sink};
use crate::util::trouble::Trouble;
use crate::util::worker::{watch, WorkerSink};
use isle_core::sys::{GpuStats, SysEvent, SystemStats};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{s, w, Result, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, FILETIME, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_BINARY, REG_DWORD, REG_QWORD, REG_VALUE_TYPE};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

const PERIOD: Duration = Duration::from_secs(1);
/// CPU and network need two samples, so the first report comes after this short baseline.
const FIRST: Duration = Duration::from_millis(250);

pub fn start(sink: Sink) -> Result<Box<dyn Provider>> {
    watch("isle-stats", sink, |sink, stopped| run(&sink, &stopped))
}

fn run(sink: &WorkerSink, stopped: &mpsc::Receiver<()>) {
    let mut gpu = Gpu::open();
    let mut cpu = cpu_times();
    let mut net = net_counters();
    let mut at = Instant::now();
    let mut wait = FIRST;
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(wait) {
        wait = PERIOD;
        let (cpu_now, net_now, now) = (cpu_times(), net_counters(), Instant::now());
        let (net_down, net_up) = net_rate(&net, &net_now, (now - at).as_secs_f64());
        let (mem_used, mem_total) = memory();
        sink.send(SysEvent::Stats(SystemStats {
            cpu: cpu_load(cpu, cpu_now),
            mem_used,
            mem_total,
            gpu: gpu.as_mut().and_then(Gpu::read),
            net_down,
            net_up,
        }));
        (cpu, net, at) = (cpu_now, net_now, now);
    }
}

/// Totals since boot over all cores, in 100 ns units. `kernel` includes `idle`.
#[derive(Clone, Copy, Default)]
struct CpuTimes {
    idle: u64,
    kernel: u64,
    user: u64,
}

fn cpu_times() -> CpuTimes {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    static TROUBLE: Trouble = Trouble::new("stats: GetSystemTimes");
    TROUBLE.check(unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) });
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    CpuTimes { idle: ticks(idle), kernel: ticks(kernel), user: ticks(user) }
}

fn cpu_load(a: CpuTimes, b: CpuTimes) -> f32 {
    let total = b.kernel.saturating_sub(a.kernel) + b.user.saturating_sub(a.user);
    if total == 0 {
        return 0.0;
    }
    let idle = b.idle.saturating_sub(a.idle);
    (1.0 - idle as f64 / total as f64).clamp(0.0, 1.0) as f32
}

/// (used, total) bytes.
fn memory() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    static TROUBLE: Trouble = Trouble::new("stats: GlobalMemoryStatusEx");
    TROUBLE.check(unsafe { GlobalMemoryStatusEx(&mut m) });
    (m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys)
}

/// Interface LUID -> (bytes in, bytes out) since it came up.
type NetCounters = HashMap<u64, (u64, u64)>;

fn net_counters() -> NetCounters {
    // Virtual adapters carry the same bytes again, so count only hardware with a connector.
    interfaces(|rows| {
        rows.iter()
            .filter(|r| is_real_adapter(r.InterfaceAndOperStatusFlags._bitfield))
            .map(|r| (unsafe { r.InterfaceLuid.Value }, (r.InOctets, r.OutOctets)))
            .collect()
    })
}

/// `flags` bits: 0 = hardware interface, 1 = filter interface, 2 = connector present.
fn is_real_adapter(flags: u8) -> bool {
    flags & 0b111 == 0b101
}

/// Bytes per second (down, up). Adapters that just appeared or whose counters reset count as zero.
fn net_rate(a: &NetCounters, b: &NetCounters, secs: f64) -> (f64, f64) {
    if secs <= 0.0 {
        return (0.0, 0.0);
    }
    let (mut down, mut up) = (0, 0);
    for (id, now) in b {
        if let Some(before) = a.get(id) {
            down += now.0.saturating_sub(before.0);
            up += now.1.saturating_sub(before.1);
        }
    }
    (down as f64 / secs, up as f64 / secs)
}

enum Gpu {
    /// The one in `NVML`.
    Nvml,
    Pdh(Pdh),
}

impl Gpu {
    fn open() -> Option<Gpu> {
        let mut nvml = nvml();
        if nvml.is_none() {
            *nvml = Nvml::open();
        }
        nvml.is_some().then_some(Gpu::Nvml).or_else(|| {
            log::info!("stats: no usable NVML, using performance counters for the GPU");
            Pdh::open().map(Gpu::Pdh)
        })
    }

    fn read(&mut self) -> Option<GpuStats> {
        match self {
            Gpu::Nvml => {
                let mut nvml = nvml();
                let nvml = nvml.as_mut()?;
                nvml.read().or_else(|| {
                    // The driver may have restarted, which invalidates the device. The library stays.
                    unsafe { (nvml.shutdown)() };
                    nvml.connect().then(|| nvml.read())?
                })
            }
            Gpu::Pdh(p) => p.read(),
        }
    }
}

type NvmlDevice = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

/// nvmlMemory_v2_t. The first version counts what the driver reserves as used, which reads
/// hundreds of MB above Task Manager.
#[repr(C)]
#[derive(Default)]
struct NvmlMemory {
    version: u32,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}

struct Library(HMODULE);

impl Library {
    /// # Safety
    /// `T` must be a function pointer type matching the export.
    unsafe fn get<T: Copy>(&self, name: PCSTR) -> Option<T> {
        const { assert!(size_of::<T>() == size_of::<usize>()) };
        unsafe { GetProcAddress(self.0, name).map(|f| std::mem::transmute_copy(&f)) }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

/// The first NVIDIA GPU, through the driver's own library.
struct Nvml {
    device: NvmlDevice,
    name: String,
    init: unsafe extern "C" fn() -> i32,
    handle: unsafe extern "C" fn(u32, *mut NvmlDevice) -> i32,
    utilization: unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> i32,
    memory: unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> i32,
    temperature: unsafe extern "C" fn(NvmlDevice, i32, *mut u32) -> i32,
    shutdown: unsafe extern "C" fn() -> i32,
    _lib: Library,
}

// SAFETY: NVML is thread-safe, and its device handles belong to the process.
unsafe impl Send for Nvml {}

/// Kept for the life of the process once it works: loading it takes long, and each load and unload leaks.
static NVML: Mutex<Option<Nvml>> = Mutex::new(None);

fn nvml() -> MutexGuard<'static, Option<Nvml>> {
    NVML.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Nvml {
    fn open() -> Option<Nvml> {
        unsafe {
            let lib = Library(LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?);
            let get_name: unsafe extern "C" fn(NvmlDevice, *mut c_char, u32) -> i32 =
                lib.get(s!("nvmlDeviceGetName"))?;
            let mut nvml = Nvml {
                device: std::ptr::null_mut(),
                name: String::new(),
                init: lib.get(s!("nvmlInit_v2"))?,
                handle: lib.get(s!("nvmlDeviceGetHandleByIndex_v2"))?,
                utilization: lib.get(s!("nvmlDeviceGetUtilizationRates"))?,
                memory: lib.get(s!("nvmlDeviceGetMemoryInfo_v2"))?,
                temperature: lib.get(s!("nvmlDeviceGetTemperature"))?,
                shutdown: lib.get(s!("nvmlShutdown"))?,
                _lib: lib,
            };
            // A failed init is still followed by nvmlShutdown on drop; NVML just reports "uninitialized".
            if !nvml.connect() {
                return None;
            }
            let mut name = [0 as c_char; 96];
            if get_name(nvml.device, name.as_mut_ptr(), name.len() as u32 - 1) == 0 {
                nvml.name = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
            }
            Some(nvml)
        }
    }

    fn connect(&mut self) -> bool {
        unsafe { (self.init)() == 0 && (self.handle)(0, &mut self.device) == 0 }
    }

    fn read(&self) -> Option<GpuStats> {
        let (mut util, mut temp) = (NvmlUtilization::default(), 0);
        let mut mem = NvmlMemory { version: size_of::<NvmlMemory>() as u32 | 2 << 24, ..Default::default() };
        unsafe {
            if (self.utilization)(self.device, &mut util) != 0 || (self.memory)(self.device, &mut mem) != 0 {
                return None;
            }
            const TEMPERATURE_GPU: i32 = 0;
            let has_temp = (self.temperature)(self.device, TEMPERATURE_GPU, &mut temp) == 0;
            Some(GpuStats {
                name: self.name.clone(),
                load: (util.gpu as f32 / 100.0).min(1.0),
                vram_used: mem.used,
                vram_total: mem.total,
                temp_c: has_temp.then_some(temp as f32),
            })
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}

/// The GPU with the most dedicated memory, through Windows' performance counters. No temperature.
struct Pdh {
    query: PDH_HQUERY,
    engines: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
    name: String,
    vram_total: u64,
}

impl Pdh {
    fn open() -> Option<Pdh> {
        let (name, vram_total) = biggest_adapter()?;
        let mut pdh = Pdh {
            query: PDH_HQUERY::default(),
            engines: PDH_HCOUNTER::default(),
            memory: PDH_HCOUNTER::default(),
            name,
            vram_total,
        };
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut pdh.query) != 0 {
                return None;
            }
            if PdhAddEnglishCounterW(pdh.query, w!(r"\GPU Engine(*)\Utilization Percentage"), 0, &mut pdh.engines) != 0
                || PdhAddEnglishCounterW(pdh.query, w!(r"\GPU Adapter Memory(*)\Dedicated Usage"), 0, &mut pdh.memory) != 0
            {
                return None;
            }
            PdhCollectQueryData(pdh.query); // baseline: utilization is a rate
        }
        Some(pdh)
    }

    fn read(&self) -> Option<GpuStats> {
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let memory = counter_values(self.memory);
        let (luid, vram) = most_used_adapter(&memory)?;
        Some(GpuStats {
            name: self.name.clone(),
            load: busiest_engine(&counter_values(self.engines), &luid),
            vram_used: vram as u64,
            vram_total: self.vram_total,
            temp_c: None,
        })
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        if !self.query.0.is_null() {
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

type RegValue = (REG_VALUE_TYPE, Vec<u8>);

/// (name, dedicated memory) from the display adapters' driver keys. Not from DXGI: having dxgi.dll
/// in the process makes RivaTuner's overlay hook commit some 50 MB, and the import is static.
fn biggest_adapter() -> Option<(String, u64)> {
    let class = Key::open(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}",
    )?;
    class
        .subkeys()
        .iter()
        .filter_map(|n| {
            let name = class.string(n, w!("DriverDesc"))?;
            let qword = class.raw(n, w!("HardwareInformation.qwMemorySize"));
            Some((name, vram_total(qword, class.raw(n, w!("HardwareInformation.MemorySize")))))
        })
        .max_by_key(|(_, vram)| *vram)
}

/// Not every driver writes `qwMemorySize`; some have only the older 32-bit `MemorySize`, as a
/// number or as raw bytes. 0 when neither is usable.
fn vram_total(qw_memory_size: Option<RegValue>, memory_size: Option<RegValue>) -> u64 {
    let number = |(kind, bytes): RegValue| match kind {
        REG_QWORD | REG_BINARY if bytes.len() == 8 => bytes.try_into().ok().map(u64::from_le_bytes),
        REG_DWORD | REG_BINARY if bytes.len() == 4 => bytes.try_into().ok().map(|b| u32::from_le_bytes(b).into()),
        _ => None,
    };
    qw_memory_size.and_then(number).or_else(|| memory_size.and_then(number)).unwrap_or(0)
}

/// (LUID tag, bytes) of the adapter using the most dedicated memory. Instances look like
/// `luid_0x00000000_0x0000abcd_phys_0`.
// shortcut: assumes that is also the adapter with the most memory, because the driver keys do not
// give the LUID; match by LUID if a machine without NVML shows the wrong GPU's load
fn most_used_adapter(memory: &[(String, f64)]) -> Option<(String, f64)> {
    let (name, bytes) = memory.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    let tag = name.to_ascii_lowercase();
    Some((tag.split("phys").next()?.to_string(), *bytes))
}

fn has_luid(instance: &str, tag: &str) -> bool {
    instance.to_ascii_lowercase().contains(tag)
}

/// Instances look like `pid_4_luid_0x00000000_0x0000abcd_phys_0_eng_3_engtype_3d`, one per
/// process and engine. Adds up the processes on each engine and takes the busiest, 0..=1.
fn busiest_engine(values: &[(String, f64)], tag: &str) -> f32 {
    let mut engines: HashMap<&str, f64> = HashMap::new();
    for (name, percent) in values.iter().filter(|(n, _)| has_luid(n, tag)) {
        let engine = name.find("luid_").map_or(name.as_str(), |i| &name[i..]);
        *engines.entry(engine).or_default() += percent;
    }
    (engines.into_values().fold(0.0, f64::max) / 100.0).clamp(0.0, 1.0) as f32
}

/// Every valid instance of a wildcard counter.
fn counter_values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    const ITEM: usize = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    let (mut bytes, mut count) = (0, 0);
    if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None) } != PDH_MORE_DATA {
        return Vec::new();
    }
    // The names are stored after the items in the same buffer, hence bytes rather than count.
    let mut items = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(ITEM)];
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items.as_mut_ptr()))
    };
    if status != 0 {
        return Vec::new();
    }
    items[..count as usize]
        .iter()
        .filter(|i| i.FmtValue.CStatus <= 1) // PDH_CSTATUS_VALID_DATA, PDH_CSTATUS_NEW_DATA
        .filter_map(|i| unsafe { Some((i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue)) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_load_from_two_samples() {
        let a = CpuTimes { idle: 100, kernel: 200, user: 50 };
        // 100 ticks pass (60 kernel, of which 25 idle, and 40 user): 75% busy.
        let b = CpuTimes { idle: 125, kernel: 260, user: 90 };
        assert!((cpu_load(a, b) - 0.75).abs() < 1e-6);
        assert_eq!(cpu_load(a, a), 0.0);
        assert_eq!(cpu_load(b, a), 0.0);
    }

    #[test]
    fn net_rate_ignores_new_and_reset_adapters() {
        let a = NetCounters::from([(1, (1000, 500)), (2, (9000, 9000)), (4, (1, 1))]);
        let b = NetCounters::from([(1, (3000, 600)), (2, (10, 10)), (3, (1 << 40, 1 << 40))]);
        assert_eq!(net_rate(&a, &b, 2.0), (1000.0, 50.0));
        assert_eq!(net_rate(&a, &b, 0.0), (0.0, 0.0));
    }

    #[test]
    fn only_physical_adapters_count() {
        assert!(is_real_adapter(0b0000_0101));
        assert!(!is_real_adapter(0b0000_0000)); // Tailscale, Hyper-V
        assert!(!is_real_adapter(0b0000_0111)); // filter layered on the real one
    }

    #[test]
    fn busiest_engine_sums_processes_on_one_adapter() {
        let v = |n: &str, p| (n.to_string(), p);
        let memory = [v("luid_0x00000000_0x0000ABCD_phys_0", 7e8), v("luid_0x00000000_0x00001111_phys_0", 2e6)];
        let (tag, bytes) = most_used_adapter(&memory).unwrap();
        assert_eq!((tag.as_str(), bytes), ("luid_0x00000000_0x0000abcd_", 7e8));
        let values = [
            v("pid_4_luid_0x00000000_0x0000ABCD_phys_0_eng_0_engtype_3D", 20.0),
            v("pid_8_luid_0x00000000_0x0000ABCD_phys_0_eng_0_engtype_3D", 15.0),
            v("pid_8_luid_0x00000000_0x0000ABCD_phys_0_eng_5_engtype_Copy", 30.0),
            v("pid_8_luid_0x00000000_0x00001111_phys_0_eng_0_engtype_3D", 99.0),
        ];
        assert!((busiest_engine(&values, &tag) - 0.35).abs() < 1e-6);
        assert_eq!(busiest_engine(&[], &tag), 0.0);
    }

    #[test]
    fn vram_total_from_either_driver_value() {
        let qword = || Some((REG_QWORD, (16u64 << 30).to_le_bytes().to_vec()));
        let small = 128u32 << 20;
        let dword = || Some((REG_DWORD, small.to_le_bytes().to_vec()));
        let binary = || Some((REG_BINARY, small.to_le_bytes().to_vec()));
        assert_eq!(vram_total(qword(), dword()), 16 << 30);
        assert_eq!(vram_total(None, dword()), 128 << 20);
        assert_eq!(vram_total(None, binary()), 128 << 20);
        assert_eq!(vram_total(None, None), 0);
        assert_eq!(vram_total(None, Some((REG_BINARY, vec![1, 2]))), 0);
    }

    /// `cargo test -- --ignored --nocapture`: exercises the fallback on a machine that has NVML.
    #[test]
    #[ignore = "reads the real GPU"]
    fn pdh_fallback_reads_the_gpu() {
        let pdh = Pdh::open().expect("no GPU");
        for _ in 0..3 {
            std::thread::sleep(PERIOD);
            println!("pdh {:?} | nvml {:?}", pdh.read(), Nvml::open().and_then(|n| n.read()));
        }
    }
}
