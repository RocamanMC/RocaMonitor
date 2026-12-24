use std::collections::{HashMap, VecDeque};
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, FILETIME};
use windows_sys::Win32::NetworkManagement::IpHelper::{GetIfTable, MIB_IFROW, MIB_IFTABLE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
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
