use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::mem::{size_of, transmute};
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, FILETIME, FreeLibrary, HMODULE,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{GetIfTable, MIB_IFROW, MIB_IFTABLE};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ,
};

pub const HISTORY_LEN: usize = 36;

#[derive(Debug, Clone, Copy)]
pub struct SystemMetrics {
    pub cpu_percent: u8,
    pub ram_percent: u8,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub net_down_kbps: f32,
    pub net_up_kbps: f32,
}

#[derive(Debug, Clone)]
pub struct TopProcess {
    pub name: String,
    pub ram_mb: u64,
    pub cpu_percent: u8,
}

#[derive(Debug, Clone)]
pub struct TopConsumers {
    pub top_cpu: Option<TopProcess>,
    pub top_ram: Option<TopProcess>,
}

pub struct MetricsHistory {
    pub cpu: VecDeque<u8>,
    pub ram: VecDeque<u8>,
}

impl MetricsHistory {
    pub fn new() -> Self {
        Self {
            cpu: VecDeque::with_capacity(HISTORY_LEN),
            ram: VecDeque::with_capacity(HISTORY_LEN),
        }
    }

    pub fn push(&mut self, m: SystemMetrics) {
        if self.cpu.len() >= HISTORY_LEN {
            self.cpu.pop_front();
        }
        if self.ram.len() >= HISTORY_LEN {
            self.ram.pop_front();
        }
        self.cpu.push_back(m.cpu_percent);
        self.ram.push_back(m.ram_percent);
    }
}

pub struct AlertTracker {
    high_cpu_streak: u8,
    high_ram_streak: u8,
    last_alert: Option<Instant>,
}

impl AlertTracker {
    pub fn new() -> Self {
        Self {
            high_cpu_streak: 0,
            high_ram_streak: 0,
            last_alert: None,
        }
    }

    pub fn check(&mut self, m: SystemMetrics, enabled: bool, threshold: u8) -> Option<String> {
        if !enabled {
            self.high_cpu_streak = 0;
            self.high_ram_streak = 0;
            return None;
        }

        if m.cpu_percent >= threshold {
            self.high_cpu_streak = self.high_cpu_streak.saturating_add(1);
        } else {
            self.high_cpu_streak = 0;
        }

        if m.ram_percent >= threshold {
            self.high_ram_streak = self.high_ram_streak.saturating_add(1);
        } else {
            self.high_ram_streak = 0;
        }

        let trigger = self.high_cpu_streak >= 4 || self.high_ram_streak >= 4;
        if !trigger {
            return None;
        }

        if let Some(prev) = self.last_alert {
            if prev.elapsed().as_secs() < 60 {
                return None;
            }
        }

        self.last_alert = Some(Instant::now());
        self.high_cpu_streak = 0;
        self.high_ram_streak = 0;

        if m.cpu_percent >= threshold && m.ram_percent >= threshold {
            Some(format!(
                "Carga crítica: CPU al {}% y RAM al {}%",
                m.cpu_percent, m.ram_percent
            ))
        } else if m.cpu_percent >= threshold {
            Some(format!("CPU sostenida al {}%", m.cpu_percent))
        } else {
            Some(format!(
                "RAM al {}% ({:.1} / {:.1} GB)",
                m.ram_percent, m.ram_used_gb, m.ram_total_gb
            ))
        }
    }
}

struct PdhCpuUtility {
    query: isize,
    counter: isize,
}

impl PdhCpuUtility {
    fn new() -> Option<Self> {
        unsafe {
            let mut query: isize = 0;
            if PdhOpenQueryW(null(), 0, &mut query) != 0 || query == 0 {
                return None;
            }

            let path: Vec<u16> = "\\Processor Information(_Total)\\% Processor Utility\0"
                .encode_utf16()
                .collect();
            let mut counter: isize = 0;
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 || counter == 0 {
                PdhCloseQuery(query);
                return None;
            }

            PdhCollectQueryData(query);
            Some(Self { query, counter })
        }
    }

    fn sample(&self) -> Option<u8> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let mut val: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
            if PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, null_mut(), &mut val) != 0
            {
                return None;
            }
            if val.CStatus != 0 {
                return None;
            }
            let pct = val.Anonymous.doubleValue.round().clamp(0.0, 100.0) as u8;
            Some(pct)
        }
    }
}

impl Drop for PdhCpuUtility {
    fn drop(&mut self) {
        unsafe {
            if self.query != 0 {
                PdhCloseQuery(self.query);
            }
        }
    }
}

pub struct MetricsSampler {
    pdh_cpu: Option<PdhCpuUtility>,
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    prev_net_in: u64,
    prev_net_out: u64,
    prev_net_time: Instant,
}

impl MetricsSampler {
    pub fn new() -> Self {
        let (idle, kernel, user) = read_system_times();
        let (net_in, net_out) = read_network_octets();
        Self {
            pdh_cpu: PdhCpuUtility::new(),
            prev_idle: idle,
            prev_kernel: kernel,
            prev_user: user,
            prev_net_in: net_in,
            prev_net_out: net_out,
            prev_net_time: Instant::now(),
        }
    }

    pub fn sample(&mut self, include_net: bool) -> SystemMetrics {
        let cpu_raw = self.sample_raw_cpu();
        let cpu_percent = self
            .pdh_cpu
            .as_ref()
            .and_then(|p| p.sample())
            .unwrap_or(cpu_raw);

        let (ram_percent, ram_used_gb, ram_total_gb) = read_memory_status();

        let (net_down_kbps, net_up_kbps) = if include_net {
            self.sample_net()
        } else {
            (0.0, 0.0)
        };

        SystemMetrics {
            cpu_percent,
            ram_percent,
            ram_used_gb,
            ram_total_gb,
            net_down_kbps,
            net_up_kbps,
        }
    }

    fn sample_raw_cpu(&mut self) -> u8 {
        let (idle, kernel, user) = read_system_times();
        let d_idle = idle.saturating_sub(self.prev_idle);
        let d_kernel = kernel.saturating_sub(self.prev_kernel);
        let d_user = user.saturating_sub(self.prev_user);

        self.prev_idle = idle;
        self.prev_kernel = kernel;
        self.prev_user = user;

        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            0
        } else {
            let busy = total.saturating_sub(d_idle);
            ((busy * 100) / total).min(100) as u8
        }
    }

    fn sample_net(&mut self) -> (f32, f32) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.prev_net_time).as_secs_f64();
        let (cur_in, cur_out) = read_network_octets();

        let down_kbps = if elapsed > 0.05 && cur_in >= self.prev_net_in {
            (((cur_in - self.prev_net_in) as f64 / 1024.0) / elapsed) as f32
        } else {
            0.0
        };
        let up_kbps = if elapsed > 0.05 && cur_out >= self.prev_net_out {
            (((cur_out - self.prev_net_out) as f64 / 1024.0) / elapsed) as f32
        } else {
            0.0
        };

        self.prev_net_in = cur_in;
        self.prev_net_out = cur_out;
        self.prev_net_time = now;

        (down_kbps, up_kbps)
    }
}

pub fn read_top_processes(limit: usize) -> Vec<TopProcess> {
    let mut list: Vec<TopProcess> = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == (-1isize as *mut _) {
            return list;
        }

        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                if pe.th32ProcessID > 4 {
                    let hproc = OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                        0,
                        pe.th32ProcessID,
                    );
                    if !hproc.is_null() {
                        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                        if K32GetProcessMemoryInfo(hproc, &mut pmc, pmc.cb) != 0 {
                            let end = pe
                                .szExeFile
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(pe.szExeFile.len());
                            let name = String::from_utf16_lossy(&pe.szExeFile[..end]);
                            let ram_mb = (pmc.WorkingSetSize as u64) / (1024 * 1024);
                            if ram_mb > 0 {
                                list.push(TopProcess {
                                    name,
                                    ram_mb,
                                    cpu_percent: 0,
                                });
                            }
                        }
                        CloseHandle(hproc);
                    }
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }

    list.sort_by(|a, b| b.ram_mb.cmp(&a.ram_mb));
    list.truncate(limit);
    list
}

pub struct ProcessSampler {
    prev_times: HashMap<u32, u64>,
    prev_sys_total: u64,
}

impl ProcessSampler {
    pub fn new() -> Self {
        let (_, k, u) = read_system_times();
        Self {
            prev_times: HashMap::new(),
            prev_sys_total: k.saturating_add(u),
        }
    }

    pub fn sample_top(&mut self) -> TopConsumers {
        let (_, sys_k, sys_u) = read_system_times();
        let sys_total = sys_k.saturating_add(sys_u);
        let sys_delta = sys_total.saturating_sub(self.prev_sys_total);
        self.prev_sys_total = sys_total;

        let mut next_times: HashMap<u32, u64> = HashMap::with_capacity(self.prev_times.len().max(64));
        let mut top_cpu: Option<TopProcess> = None;
        let mut top_ram: Option<TopProcess> = None;

        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap == (-1isize as *mut _) {
                return TopConsumers { top_cpu, top_ram };
            }

            let mut pe: PROCESSENTRY32W = std::mem::zeroed();
            pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;

            if Process32FirstW(snap, &mut pe) != 0 {
                loop {
                    let pid = pe.th32ProcessID;
                    if pid > 4 {
                        let hproc = OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                            0,
                            pid,
                        );
                        if !hproc.is_null() {
                            let mut ft_c = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                            let mut ft_e = ft_c;
                            let mut ft_k = ft_c;
                            let mut ft_u = ft_c;

                            let mut cpu_pct: u8 = 0;
                            if GetProcessTimes(hproc, &mut ft_c, &mut ft_e, &mut ft_k, &mut ft_u) != 0 {
                                let proc_t = ft_to_u64(ft_k).saturating_add(ft_to_u64(ft_u));
                                if let Some(&prev_t) = self.prev_times.get(&pid) {
                                    if sys_delta > 0 {
                                        let d = proc_t.saturating_sub(prev_t);
                                        cpu_pct = ((d * 100) / sys_delta).min(100) as u8;
                                    }
                                }
                                next_times.insert(pid, proc_t);
                            }

                            let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                            pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                            let ram_mb = if K32GetProcessMemoryInfo(hproc, &mut pmc, pmc.cb) != 0 {
                                (pmc.WorkingSetSize as u64) / (1024 * 1024)
                            } else {
                                0
                            };

                            CloseHandle(hproc);

                            let end = pe
                                .szExeFile
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(pe.szExeFile.len());
                            let raw_name = String::from_utf16_lossy(&pe.szExeFile[..end]);
                            let clean_name = raw_name
                                .strip_suffix(".exe")
                                .or_else(|| raw_name.strip_suffix(".EXE"))
                                .unwrap_or(&raw_name)
                                .to_string();

                            if top_cpu.as_ref().map(|p| cpu_pct > p.cpu_percent).unwrap_or(true) {
                                top_cpu = Some(TopProcess {
                                    name: clean_name.clone(),
                                    ram_mb,
                                    cpu_percent: cpu_pct,
                                });
                            }
                            if ram_mb > 0
                                && top_ram.as_ref().map(|p| ram_mb > p.ram_mb).unwrap_or(true)
                            {
                                top_ram = Some(TopProcess {
                                    name: clean_name,
                                    ram_mb,
                                    cpu_percent: cpu_pct,
                                });
                            }
                        }
                    }
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }

        self.prev_times = next_times;
        TopConsumers { top_cpu, top_ram }
    }
}

#[inline]
fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn read_system_times() -> (u64, u64, u64) {
    let mut idle = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = idle;
    let mut user = idle;

    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return (0, 0, 0);
    }
    (ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user))
}

fn read_memory_status() -> (u8, f32, f32) {
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };

    let ok = unsafe { GlobalMemoryStatusEx(&mut mem) };
    if ok == 0 {
        return (0, 0.0, 0.0);
    }

    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let total_gb = (mem.ullTotalPhys as f64 / GB) as f32;
    let used_gb = (mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys) as f64 / GB) as f32;
    let pct = (mem.dwMemoryLoad.min(100)) as u8;
    (pct, used_gb, total_gb)
}

fn read_network_octets() -> (u64, u64) {
    unsafe {
        let mut size: u32 = 0;
        let ret = GetIfTable(null_mut(), &mut size, 0);
        if ret != ERROR_INSUFFICIENT_BUFFER && ret != 0 {
            return (0, 0);
        }
        if size == 0 {
            return (0, 0);
        }

        let mut buf = vec![0u8; size as usize];
        let table = buf.as_mut_ptr() as *mut MIB_IFTABLE;
        if GetIfTable(table, &mut size, 0) != 0 {
            return (0, 0);
        }

        let count = (*table).dwNumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).table.as_ptr() as *const MIB_IFROW, count);
        let mut total_in: u64 = 0;
        let mut total_out: u64 = 0;

        for row in rows {
            if row.dwType != 24 && row.dwOperStatus >= 4 {
                total_in = total_in.saturating_add(row.dwInOctets as u64);
                total_out = total_out.saturating_add(row.dwOutOctets as u64);
            }
        }
        (total_in, total_out)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct GpuStats {
    pub temp_c: Option<u32>,
    pub util_percent: u8,
    pub vram_used_gb: f32,
    pub vram_total_gb: f32,
}

#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

type FnNvmlShutdown = unsafe extern "C" fn() -> i32;
type FnNvmlGetTemp = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type FnNvmlGetUtil = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32;
type FnNvmlGetMem = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32;

/// Lector bajo demanda de GPU NVIDIA vía `nvml.dll`.
/// Se carga al abrir el Dashboard y se descarga por completo en `Drop`.
pub struct NvmlGpuSampler {
    lib: HMODULE,
    device: *mut c_void,
    fn_shutdown: FnNvmlShutdown,
    fn_get_temp: FnNvmlGetTemp,
    fn_get_util: Option<FnNvmlGetUtil>,
    fn_get_mem: Option<FnNvmlGetMem>,
}

impl NvmlGpuSampler {
    pub fn new() -> Option<Self> {
        unsafe {
            let dll: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
            let lib = LoadLibraryW(dll.as_ptr());
            if lib.is_null() {
                return None;
            }

            let init_ptr = GetProcAddress(lib, b"nvmlInit_v2\0".as_ptr())
                .or_else(|| GetProcAddress(lib, b"nvmlInit\0".as_ptr()));
            let shutdown_ptr = GetProcAddress(lib, b"nvmlShutdown\0".as_ptr());
            let handle_ptr = GetProcAddress(lib, b"nvmlDeviceGetHandleByIndex_v2\0".as_ptr())
                .or_else(|| GetProcAddress(lib, b"nvmlDeviceGetHandleByIndex\0".as_ptr()));
            let temp_ptr = GetProcAddress(lib, b"nvmlDeviceGetTemperature\0".as_ptr());

            let (Some(init_p), Some(shut_p), Some(hand_p), Some(temp_p)) =
                (init_ptr, shutdown_ptr, handle_ptr, temp_ptr)
            else {
                FreeLibrary(lib);
                return None;
            };

            let fn_init: unsafe extern "C" fn() -> i32 = transmute(init_p);
            let fn_shutdown: FnNvmlShutdown = transmute(shut_p);
            let fn_get_handle: unsafe extern "C" fn(u32, *mut *mut c_void) -> i32 =
                transmute(hand_p);
            let fn_get_temp: FnNvmlGetTemp = transmute(temp_p);

            if fn_init() != 0 {
                FreeLibrary(lib);
                return None;
            }

            let mut device: *mut c_void = null_mut();
            if fn_get_handle(0, &mut device) != 0 || device.is_null() {
                fn_shutdown();
                FreeLibrary(lib);
                return None;
            }

            let fn_get_util: Option<FnNvmlGetUtil> =
                GetProcAddress(lib, b"nvmlDeviceGetUtilizationRates\0".as_ptr())
                    .map(|p| transmute(p));
            let fn_get_mem: Option<FnNvmlGetMem> =
                GetProcAddress(lib, b"nvmlDeviceGetMemoryInfo\0".as_ptr()).map(|p| transmute(p));

            Some(Self {
                lib,
                device,
                fn_shutdown,
                fn_get_temp,
                fn_get_util,
                fn_get_mem,
            })
        }
    }

    pub fn sample(&self) -> Option<GpuStats> {
        unsafe {
            let mut temp_c: u32 = 0;
            if (self.fn_get_temp)(self.device, 0, &mut temp_c) != 0 {
                return None;
            }

            let mut util_percent = 0u8;
            if let Some(f) = self.fn_get_util {
                let mut util = NvmlUtilization { gpu: 0, memory: 0 };
                if f(self.device, &mut util) == 0 {
                    util_percent = util.gpu.min(100) as u8;
                }
            }

            let (mut vram_used_gb, mut vram_total_gb) = (0.0f32, 0.0f32);
            if let Some(f) = self.fn_get_mem {
                let mut mem = NvmlMemory {
                    total: 0,
                    free: 0,
                    used: 0,
                };
                if f(self.device, &mut mem) == 0 && mem.total > 0 {
                    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
                    vram_used_gb = (mem.used as f64 / GB) as f32;
                    vram_total_gb = (mem.total as f64 / GB) as f32;
                }
            }

            Some(GpuStats {
                temp_c: Some(temp_c),
                util_percent,
                vram_used_gb,
                vram_total_gb,
            })
        }
    }
}

impl Drop for NvmlGpuSampler {
    fn drop(&mut self) {
        unsafe {
            (self.fn_shutdown)();
            FreeLibrary(self.lib);
        }
    }
}

#[repr(C)]
struct AdlTemperature {
    i_size: i32,
    i_temperature: i32,
}

#[repr(C)]
struct AdlPmActivity {
    i_size: i32,
    i_engine_clock: i32,
    i_memory_clock: i32,
    i_vddc: i32,
    i_activity_percent: i32,
    i_current_performance_level: i32,
    i_current_bus_speed: i32,
    i_current_bus_lanes: i32,
    i_maximum_bus_lanes: i32,
    i_reserved: i32,
}

type AdlMallocCb = unsafe extern "system" fn(i32) -> *mut c_void;
type FnAdl2Destroy = unsafe extern "C" fn(*mut c_void) -> i32;
type FnAdl2OdNTemp = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32) -> i32;
type FnAdl2Od5Temp = unsafe extern "C" fn(*mut c_void, i32, i32, *mut AdlTemperature) -> i32;
type FnAdl2Od5Activity = unsafe extern "C" fn(*mut c_void, i32, *mut AdlPmActivity) -> i32;

unsafe extern "system" fn adl_malloc(size: i32) -> *mut c_void {
    if size <= 0 {
        return null_mut();
    }
    unsafe {
        windows_sys::Win32::System::Memory::HeapAlloc(
            windows_sys::Win32::System::Memory::GetProcessHeap(),
            0,
            size as usize,
        )
    }
}

struct AdlGpuSampler {
    lib: HMODULE,
    ctx: *mut c_void,
    fn_destroy: FnAdl2Destroy,
    fn_odn_temp: Option<FnAdl2OdNTemp>,
    fn_od5_temp: Option<FnAdl2Od5Temp>,
    fn_od5_act: Option<FnAdl2Od5Activity>,
}

impl AdlGpuSampler {
    fn new() -> Option<Self> {
        unsafe {
            let dll: Vec<u16> = "atiadlxx.dll\0".encode_utf16().collect();
            let lib = LoadLibraryW(dll.as_ptr());
            if lib.is_null() {
                return None;
            }

            let create_p = GetProcAddress(lib, b"ADL2_Main_Control_Create\0".as_ptr());
            let destroy_p = GetProcAddress(lib, b"ADL2_Main_Control_Destroy\0".as_ptr());
            let num_p = GetProcAddress(lib, b"ADL2_Adapter_NumberOfAdapters_Get\0".as_ptr());

            let (Some(create_p), Some(destroy_p), Some(num_p)) = (create_p, destroy_p, num_p) else {
                FreeLibrary(lib);
                return None;
            };

            let fn_create: unsafe extern "C" fn(AdlMallocCb, i32, *mut *mut c_void) -> i32 =
                transmute(create_p);
            let fn_destroy: FnAdl2Destroy = transmute(destroy_p);
            let fn_num: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32 = transmute(num_p);

            let mut ctx: *mut c_void = null_mut();
            if fn_create(adl_malloc, 1, &mut ctx) != 0 || ctx.is_null() {
                FreeLibrary(lib);
                return None;
            }

            let mut count: i32 = 0;
            if fn_num(ctx, &mut count) != 0 || count <= 0 {
                fn_destroy(ctx);
                FreeLibrary(lib);
                return None;
            }

            let fn_odn_temp: Option<FnAdl2OdNTemp> =
                GetProcAddress(lib, b"ADL2_OverdriveN_Temperature_Get\0".as_ptr())
                    .map(|p| transmute(p));
            let fn_od5_temp: Option<FnAdl2Od5Temp> =
                GetProcAddress(lib, b"ADL2_Overdrive5_Temperature_Get\0".as_ptr())
                    .map(|p| transmute(p));
            let fn_od5_act: Option<FnAdl2Od5Activity> =
                GetProcAddress(lib, b"ADL2_Overdrive5_CurrentActivity_Get\0".as_ptr())
                    .map(|p| transmute(p));

            if fn_odn_temp.is_none() && fn_od5_temp.is_none() {
                fn_destroy(ctx);
                FreeLibrary(lib);
                return None;
            }

            Some(Self {
                lib,
                ctx,
                fn_destroy,
                fn_odn_temp,
                fn_od5_temp,
                fn_od5_act,
            })
        }
    }

    fn sample(&self) -> Option<GpuStats> {
        unsafe {
            let mut temp_c: Option<u32> = None;

            if let Some(f) = self.fn_odn_temp {
                let mut milli: i32 = 0;
                if f(self.ctx, 0, 1, &mut milli) == 0 && milli > 0 {
                    temp_c = Some((milli / 1000) as u32);
                }
            }
            if temp_c.is_none() {
                if let Some(f) = self.fn_od5_temp {
                    let mut t = AdlTemperature {
                        i_size: size_of::<AdlTemperature>() as i32,
                        i_temperature: 0,
                    };
                    if f(self.ctx, 0, 0, &mut t) == 0 && t.i_temperature > 0 {
                        temp_c = Some((t.i_temperature / 1000) as u32);
                    }
                }
            }

            let mut util_percent = 0u8;
            if let Some(f) = self.fn_od5_act {
                let mut act: AdlPmActivity = std::mem::zeroed();
                act.i_size = size_of::<AdlPmActivity>() as i32;
                if f(self.ctx, 0, &mut act) == 0 {
                    util_percent = act.i_activity_percent.clamp(0, 100) as u8;
                }
            }

            temp_c.map(|tc| GpuStats {
                temp_c: Some(tc),
                util_percent,
                vram_used_gb: 0.0,
                vram_total_gb: 0.0,
            })
        }
    }
}

impl Drop for AdlGpuSampler {
    fn drop(&mut self) {
        unsafe {
            (self.fn_destroy)(self.ctx);
            FreeLibrary(self.lib);
        }
    }
}

struct PdhGpu3dSampler {
    query: isize,
    counter: isize,
}

impl PdhGpu3dSampler {
    fn new() -> Option<Self> {
        unsafe {
            let mut query: isize = 0;
            if PdhOpenQueryW(null(), 0, &mut query) != 0 || query == 0 {
                return None;
            }
            let path: Vec<u16> = "\\GPU Engine(*engtype_3D)\\Utilization Percentage\0"
                .encode_utf16()
                .collect();
            let mut counter: isize = 0;
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 || counter == 0 {
                PdhCloseQuery(query);
                return None;
            }
            PdhCollectQueryData(query);
            Some(Self { query, counter })
        }
    }

    fn sample(&self) -> Option<u8> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let mut val: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
            if PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, null_mut(), &mut val) != 0 {
                return None;
            }
            let v = val.Anonymous.doubleValue;
            if !v.is_finite() || v < 0.0 {
                return None;
            }
            Some(v.round().clamp(0.0, 100.0) as u8)
        }
    }
}

impl Drop for PdhGpu3dSampler {
    fn drop(&mut self) {
        unsafe {
            if self.query != 0 {
                PdhCloseQuery(self.query);
            }
        }
    }
}

enum GpuBackend {
    Nvml(NvmlGpuSampler),
    Adl(AdlGpuSampler, Option<PdhGpu3dSampler>),
    Pdh(PdhGpu3dSampler),
}

/// Lector universal de GPU bajo demanda (solo activo mientras el Dashboard está abierto).
/// Soporta NVIDIA (NVML), AMD (ADL) y cualquier GPU en Windows 10/11 (Intel/AMD/NVIDIA vía PDH 3D).
pub struct GpuSampler(GpuBackend);

impl GpuSampler {
    pub fn new() -> Option<Self> {
        if let Some(nv) = NvmlGpuSampler::new() {
            return Some(Self(GpuBackend::Nvml(nv)));
        }
        if let Some(adl) = AdlGpuSampler::new() {
            return Some(Self(GpuBackend::Adl(adl, PdhGpu3dSampler::new())));
        }
        PdhGpu3dSampler::new().map(|p| Self(GpuBackend::Pdh(p)))
    }

    pub fn sample(&self) -> Option<GpuStats> {
        match &self.0 {
            GpuBackend::Nvml(nv) => nv.sample(),
            GpuBackend::Adl(adl, pdh) => {
                let mut st = adl.sample().unwrap_or(GpuStats {
                    temp_c: None,
                    util_percent: 0,
                    vram_used_gb: 0.0,
                    vram_total_gb: 0.0,
                });
                if st.util_percent == 0 {
                    if let Some(u) = pdh.as_ref().and_then(|p| p.sample()) {
                        st.util_percent = u;
                    }
                }
                Some(st)
            }
            GpuBackend::Pdh(pdh) => pdh.sample().map(|u| GpuStats {
                temp_c: None,
                util_percent: u,
                vram_used_gb: 0.0,
                vram_total_gb: 0.0,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DiskInfo {
    pub letter: char,
    pub free_gb: f32,
    pub total_gb: f32,
    pub used_percent: u8,
}

/// Lee el espacio libre/total de los discos locales fijos (sin permisos de admin).
pub fn read_fixed_disks() -> Vec<DiskInfo> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return out;
    }

    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    for i in 0..26u32 {
        if (mask & (1 << i)) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
        let dtype = unsafe { GetDriveTypeW(root.as_ptr()) };
        if dtype != 3 {
            // DRIVE_FIXED = 3
            continue;
        }

        let mut avail: u64 = 0;
        let mut total: u64 = 0;
        let mut free: u64 = 0;
        let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) };
        if ok != 0 && total > 0 {
            let total_gb = (total as f64 / GB) as f32;
            let free_gb = (avail as f64 / GB) as f32;
            let used = total.saturating_sub(avail);
            let used_percent = ((used as f64 * 100.0) / total as f64).round().clamp(0.0, 100.0) as u8;
            out.push(DiskInfo {
                letter,
                free_gb,
                total_gb,
                used_percent,
            });
            if out.len() >= 3 {
                break;
            }
        }
    }
    out
}
