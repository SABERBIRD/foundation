//! What the device is: the processor and its instruction sets, the memory, the graphics cards with their
//! own memory, the free disk under the data folder, and whether it has a battery. Asking takes well under a
//! second and changes nothing; the programs it asks (`reg`, `nvidia-smi`) come with Windows and the NVIDIA
//! driver and run without a window.

use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// A graphics card's maker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

impl Vendor {
    pub fn key(self) -> &'static str {
        match self {
            Vendor::Nvidia => "nvidia",
            Vendor::Amd => "amd",
            Vendor::Intel => "intel",
            Vendor::Apple => "apple",
            Vendor::Other => "other",
        }
    }

    pub fn from_key(k: &str) -> Vendor {
        match k {
            "nvidia" => Vendor::Nvidia,
            "amd" => Vendor::Amd,
            "intel" => Vendor::Intel,
            "apple" => Vendor::Apple,
            _ => Vendor::Other,
        }
    }

    /// From a name or a PCI vendor id.
    pub fn guess(name: &str, pci: Option<&str>) -> Vendor {
        let pci = pci.unwrap_or("").to_ascii_lowercase();
        let n = name.to_ascii_lowercase();
        if pci.contains("10de") || n.contains("nvidia") || n.contains("geforce") || n.contains("quadro") {
            Vendor::Nvidia
        } else if pci.contains("1002") || n.contains("amd") || n.contains("radeon") {
            Vendor::Amd
        } else if pci.contains("8086") || n.contains("intel") {
            Vendor::Intel
        } else if n.contains("apple") {
            Vendor::Apple
        } else {
            Vendor::Other
        }
    }
}

/// A graphics card.
#[derive(Debug, Clone, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub vendor: Vendor,
    /// Its own memory in MiB (0: it shares the main memory, or the system did not say).
    pub vram_mb: u64,
    /// NVIDIA's compute capability (6.1 for the GTX 1070), when `nvidia-smi` says it.
    pub compute: Option<(u32, u32)>,
    pub driver: Option<String>,
}

impl Gpu {
    /// A card of its own with memory enough to hold models (not the processor's built-in graphics).
    pub fn discrete(&self) -> bool {
        self.vram_mb >= 2048 && self.vendor != Vendor::Apple
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name, "vendor": self.vendor.key(), "vram_mb": self.vram_mb,
            "compute": self.compute.map(|(a, b)| format!("{a}.{b}")), "driver": self.driver,
        })
    }

    fn from_json(v: &Value) -> Gpu {
        Gpu {
            name: v["name"].as_str().unwrap_or("").to_string(),
            vendor: Vendor::from_key(v["vendor"].as_str().unwrap_or("")),
            vram_mb: v["vram_mb"].as_u64().unwrap_or(0),
            compute: v["compute"].as_str().and_then(parse_compute),
            driver: v["driver"].as_str().map(str::to_string),
        }
    }
}

/// What the device is.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    /// `windows`, `linux`, `macos`.
    pub os: String,
    /// The computer's name, for telling devices apart in a shared folder.
    pub machine: String,
    pub cpu: String,
    /// Threads the processor runs at once.
    pub threads: usize,
    /// Instruction sets that make models faster (`avx2`, `fma`, `avx512f`, `avx_vnni`, `neon`).
    pub features: Vec<String>,
    pub ram_mb: u64,
    pub ram_free_mb: u64,
    pub gpus: Vec<Gpu>,
    /// Free space where the data folder lies.
    pub disk_free_mb: Option<u64>,
    pub has_battery: bool,
}

/// How long `Probe::recent` answers from the last look: the card, the processor and the memory do not
/// change while the window is open, and asking the system again (the driver's `nvidia-smi`, the registry
/// on Windows) takes seconds a button press must not wait for.
const RECENT: std::time::Duration = std::time::Duration::from_secs(120);

static LAST: std::sync::Mutex<Option<(std::path::PathBuf, std::time::Instant, Probe)>> =
    std::sync::Mutex::new(None);

impl Probe {
    /// The last look at this device for this data folder if it is fresh, else a new one. For the lists
    /// a window shows (what fits, what is installed); the device check itself asks afresh.
    pub fn recent(data: &Path) -> Probe {
        if let Some((d, at, p)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if d == data && at.elapsed() < RECENT {
                return p.clone();
            }
        }
        let p = Probe::detect(data);
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((data.to_path_buf(), std::time::Instant::now(), p.clone()));
        p
    }

    /// Ask the system about this device; `data` is the data folder (for the free disk).
    pub fn detect(data: &Path) -> Probe {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let (ram_mb, ram_free_mb) = imp::memory();
        let mut gpus = imp::gpus();
        merge_nvidia(&mut gpus, nvidia_smi());
        Probe {
            os: std::env::consts::OS.to_string(),
            machine: machine_name(),
            cpu: imp::cpu_name().unwrap_or_else(|| std::env::consts::ARCH.to_string()),
            threads,
            features: cpu_features(),
            ram_mb,
            ram_free_mb,
            gpus,
            disk_free_mb: imp::disk_free(data),
            has_battery: imp::has_battery(),
        }
    }

    /// The best card of its own, if any.
    pub fn best_gpu(&self) -> Option<&Gpu> {
        self.gpus
            .iter()
            .filter(|g| g.discrete())
            .max_by_key(|g| g.vram_mb)
    }

    /// Any card DirectML can use (Windows, a card of its own or built into the processor).
    pub fn directml_gpu(&self) -> Option<&Gpu> {
        if self.os != "windows" {
            return None;
        }
        self.best_gpu().or_else(|| {
            self.gpus
                .iter()
                .find(|g| matches!(g.vendor, Vendor::Intel | Vendor::Amd | Vendor::Nvidia))
        })
    }

    /// An NVIDIA card CUDA can use.
    pub fn cuda_gpu(&self) -> Option<&Gpu> {
        if self.os == "macos" {
            return None;
        }
        self.gpus
            .iter()
            .filter(|g| g.vendor == Vendor::Nvidia)
            .max_by_key(|g| g.vram_mb)
    }

    /// Changes when the hardware that matters for the models changes (not when the computer is renamed
    /// or memory use moves): processor, threads, memory to the gigabyte, graphics cards and their memory.
    pub fn fingerprint(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.os.as_bytes());
        h.update(self.cpu.trim().as_bytes());
        h.update(self.threads.to_le_bytes());
        h.update(((self.ram_mb + 512) / 1024).to_le_bytes());
        let mut gpus: Vec<String> = self
            .gpus
            .iter()
            .map(|g| format!("{}|{}", g.name.trim(), (g.vram_mb + 512) / 1024))
            .collect();
        gpus.sort();
        h.update(gpus.join(";").as_bytes());
        let d = h.finalize();
        d.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "os": self.os, "machine": self.machine, "cpu": self.cpu, "threads": self.threads,
            "features": self.features, "ram_mb": self.ram_mb, "ram_free_mb": self.ram_free_mb,
            "gpus": self.gpus.iter().map(Gpu::to_json).collect::<Vec<_>>(),
            "disk_free_mb": self.disk_free_mb, "has_battery": self.has_battery,
            "fingerprint": self.fingerprint(),
        })
    }

    pub fn from_json(v: &Value) -> Probe {
        Probe {
            os: v["os"].as_str().unwrap_or("").to_string(),
            machine: v["machine"].as_str().unwrap_or("").to_string(),
            cpu: v["cpu"].as_str().unwrap_or("").to_string(),
            threads: v["threads"].as_u64().unwrap_or(1) as usize,
            features: v["features"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            ram_mb: v["ram_mb"].as_u64().unwrap_or(0),
            ram_free_mb: v["ram_free_mb"].as_u64().unwrap_or(0),
            gpus: v["gpus"]
                .as_array()
                .map(|a| a.iter().map(Gpu::from_json).collect())
                .unwrap_or_default(),
            disk_free_mb: v["disk_free_mb"].as_u64(),
            has_battery: v["has_battery"].as_bool().unwrap_or(false),
        }
    }

    /// For the user, a few lines.
    pub fn lines_uk(&self) -> Vec<String> {
        let mut out = vec![format!(
            "Процесор: {} ({} потоків{})",
            self.cpu,
            self.threads,
            if self.features.is_empty() {
                String::new()
            } else {
                format!(", {}", self.features.join(", "))
            }
        )];
        if self.ram_mb > 0 {
            out.push(format!("Пам'ять: {:.0} ГБ", self.ram_mb as f64 / 1024.0));
        }
        if self.gpus.is_empty() {
            out.push("Відеокарта: не знайдено".into());
        }
        for g in &self.gpus {
            let mem = if g.vram_mb > 0 {
                format!(", {:.0} ГБ своєї пам'яті", g.vram_mb as f64 / 1024.0)
            } else {
                ", спільна пам'ять з процесором".to_string()
            };
            out.push(format!("Відеокарта: {}{mem}", g.name));
        }
        if let Some(d) = self.disk_free_mb {
            out.push(format!("Вільно на диску з архівом: {:.0} ГБ", d as f64 / 1024.0));
        }
        if self.has_battery {
            out.push("Є батарея (ноутбук)".into());
        }
        out
    }
}

/// The free room on the disk of a folder (of its nearest folder that exists), MB; `None` when the system
/// does not say.
pub fn disk_free(folder: &std::path::Path) -> Option<u64> {
    imp::disk_free(folder)
}

/// This computer's name (the device file is named after it).
pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "цей-пристрій".to_string())
}

fn cpu_features() -> Vec<String> {
    #[allow(unused_mut)]
    let mut f: Vec<&str> = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::arch::is_x86_feature_detected!("avx2") {
            f.push("avx2");
        }
        if std::arch::is_x86_feature_detected!("fma") {
            f.push("fma");
        }
        if std::arch::is_x86_feature_detected!("avx512f") {
            f.push("avx512f");
        }
        if std::arch::is_x86_feature_detected!("avxvnni") {
            f.push("avx_vnni");
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        f.push("neon");
    }
    f.into_iter().map(str::to_string).collect()
}

/// `6.1` → (6, 1).
fn parse_compute(s: &str) -> Option<(u32, u32)> {
    let (a, b) = s.trim().split_once('.')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// A program that comes with the system or the driver, run without a window; its output, or `None`.
pub(crate) fn run_quiet(program: &str, args: &[&str]) -> Option<String> {
    let mut c = Command::new(program);
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes over the window
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    (!text.trim().is_empty()).then_some(text)
}

/// NVIDIA cards as the driver's `nvidia-smi` reports them (older drivers do not know `compute_cap`).
fn nvidia_smi() -> Vec<Gpu> {
    let full = run_quiet(
        "nvidia-smi",
        &[
            "--query-gpu=name,memory.total,driver_version,compute_cap",
            "--format=csv,noheader,nounits",
        ],
    );
    let text = full.filter(|t| !t.contains("not a valid field")).or_else(|| {
        run_quiet(
            "nvidia-smi",
            &[
                "--query-gpu=name,memory.total,driver_version",
                "--format=csv,noheader,nounits",
            ],
        )
    });
    text.map(|t| parse_nvidia_smi(&t)).unwrap_or_default()
}

/// Lines of `name, MiB, driver[, compute]`.
pub fn parse_nvidia_smi(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            if f.len() < 2 || f[0].is_empty() {
                return None;
            }
            let vram_mb = f[1].parse::<u64>().ok()?;
            Some(Gpu {
                name: f[0].to_string(),
                vendor: Vendor::Nvidia,
                vram_mb,
                driver: f.get(2).filter(|d| !d.is_empty()).map(|d| d.to_string()),
                compute: f.get(3).and_then(|c| parse_compute(c)),
            })
        })
        .collect()
}

/// `nvidia-smi` knows NVIDIA cards best: its cards replace the system's NVIDIA entries.
pub fn merge_nvidia(gpus: &mut Vec<Gpu>, nvidia: Vec<Gpu>) {
    if nvidia.is_empty() {
        return;
    }
    gpus.retain(|g| g.vendor != Vendor::Nvidia);
    gpus.extend(nvidia);
}

/// The display adapters in the output of
/// `reg query HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-…} /s`: each subkey with a
/// `DriverDesc`, its memory from `HardwareInformation.qwMemorySize` (or `.MemorySize`), its maker from
/// `MatchingDeviceId`. Remote and basic display adapters are left out.
pub fn parse_reg_gpus(text: &str) -> Vec<Gpu> {
    struct Key {
        desc: Option<String>,
        mem: Option<u64>,
        pci: Option<String>,
    }
    let mut keys: Vec<Key> = Vec::new();
    for line in text.lines() {
        let l = line.trim_end();
        if l.starts_with("HKEY_") {
            keys.push(Key {
                desc: None,
                mem: None,
                pci: None,
            });
            continue;
        }
        let Some(k) = keys.last_mut() else { continue };
        let parts: Vec<&str> = l.trim().splitn(3, "    ").map(str::trim).collect();
        if parts.len() < 3 {
            continue;
        }
        let (name, kind, value) = (parts[0], parts[1], parts[2]);
        match name {
            "DriverDesc" => k.desc = Some(value.to_string()),
            "MatchingDeviceId" => k.pci = Some(value.to_string()),
            "HardwareInformation.qwMemorySize" | "HardwareInformation.MemorySize" => {
                let bytes = match kind {
                    "REG_QWORD" | "REG_DWORD" => {
                        u64::from_str_radix(value.trim_start_matches("0x"), 16).ok()
                    }
                    // little-endian bytes as hex
                    "REG_BINARY" => {
                        let b: Vec<u8> = (0..value.len() / 2)
                            .filter_map(|i| u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok())
                            .collect();
                        Some(b.iter().rev().fold(0u64, |a, &x| (a << 8) | u64::from(x)))
                    }
                    _ => None,
                };
                if let Some(b) = bytes {
                    // qwMemorySize wins over the 32-bit MemorySize (which stops at 4 GB)
                    if name.ends_with("qwMemorySize") || k.mem.is_none() {
                        k.mem = Some(b);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out: Vec<Gpu> = Vec::new();
    for k in keys {
        let Some(desc) = k.desc else { continue };
        let low = desc.to_lowercase();
        if low.contains("basic display") || low.contains("remote") || low.contains("indirect") {
            continue;
        }
        if out.iter().any(|g| g.name == desc) {
            continue;
        }
        out.push(Gpu {
            vendor: Vendor::guess(&desc, k.pci.as_deref()),
            name: desc,
            vram_mb: k.mem.unwrap_or(0) / (1024 * 1024),
            compute: None,
            driver: None,
        });
    }
    out
}

/// `MemTotal` and `MemAvailable` of `/proc/meminfo`, in MiB.
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let field = |name: &str| {
        text.lines()
            .find(|l| l.starts_with(name))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(0, |kb| kb / 1024)
    };
    (field("MemTotal:"), field("MemAvailable:"))
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use super::{parse_reg_gpus, run_quiet, Gpu};

    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }

    pub fn memory() -> (u64, u64) {
        let mut m = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        // SAFETY: the struct has the layout of MEMORYSTATUSEX, its length set, and lives through the call.
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
            return (0, 0);
        }
        (m.total_phys / (1024 * 1024), m.avail_phys / (1024 * 1024))
    }

    pub fn has_battery() -> bool {
        let mut s = SystemPowerStatus::default();
        // SAFETY: the struct has the layout of SYSTEM_POWER_STATUS and lives through the call.
        if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
            return false;
        }
        // 128: no system battery; 255: unknown
        s.battery_flag != 128 && s.battery_flag != 255
    }

    pub fn disk_free(data: &Path) -> Option<u64> {
        let mut dir = data.to_path_buf();
        while !dir.exists() {
            dir = dir.parent()?.to_path_buf();
        }
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut free, mut total, mut all) = (0u64, 0u64, 0u64);
        // SAFETY: a NUL-ended wide string and three out-parameters that live through the call.
        if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut all) } == 0 {
            return None;
        }
        Some(free / (1024 * 1024))
    }

    pub fn cpu_name() -> Option<String> {
        let out = run_quiet(
            "reg",
            &[
                "query",
                r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0",
                "/v",
                "ProcessorNameString",
            ],
        )?;
        out.lines()
            .find(|l| l.contains("ProcessorNameString"))
            .and_then(|l| l.split("REG_SZ").nth(1))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn gpus() -> Vec<Gpu> {
        run_quiet(
            "reg",
            &[
                "query",
                r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}",
                "/s",
            ],
        )
        .map(|t| parse_reg_gpus(&t))
        .unwrap_or_default()
    }
}

/// Free space for this user on the disk of `data`, MiB.
#[cfg(unix)]
fn unix_disk_free(data: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let mut dir = data.to_path_buf();
    while !dir.exists() {
        dir = dir.parent()?.to_path_buf();
    }
    let c = CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a NUL-ended path and a zeroed statvfs that lives through the call.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut s) != 0 {
            return None;
        }
        Some((s.f_bavail as u64).saturating_mul(s.f_frsize as u64) / (1024 * 1024))
    }
}

/// Memory a program can still get, MiB, from what `vm_stat` prints on a Mac: free pages, and pages the system gives
/// back at once.
#[cfg(any(target_os = "macos", test))]
fn parse_vm_stat(text: &str) -> u64 {
    let page = text
        .split_once("page size of ")
        .and_then(|(_, r)| r.split_whitespace().next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(4096);
    let pages: u64 = text
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(name, _)| ["Pages free", "Pages inactive", "Pages speculative", "Pages purgeable"].contains(name))
        .filter_map(|(_, n)| n.trim().trim_end_matches('.').parse::<u64>().ok())
        .sum();
    pages * page / (1024 * 1024)
}

/// A Mac has no `/proc` and no `/sys`: the programs that come with it answer instead.
#[cfg(target_os = "macos")]
mod imp {
    use super::{parse_vm_stat, run_quiet, Gpu};

    pub(super) use super::unix_disk_free as disk_free;

    fn sysctl(name: &str) -> Option<String> {
        run_quiet("/usr/sbin/sysctl", &["-n", name]).map(|s| s.trim().to_string())
    }

    pub fn memory() -> (u64, u64) {
        let total = sysctl("hw.memsize").and_then(|s| s.parse::<u64>().ok()).map_or(0, |b| b / (1024 * 1024));
        let free = run_quiet("/usr/bin/vm_stat", &[]).map_or(0, |t| parse_vm_stat(&t));
        (total, free.min(total))
    }

    pub fn has_battery() -> bool {
        run_quiet("/usr/bin/pmset", &["-g", "batt"]).is_some_and(|t| t.contains("InternalBattery"))
    }

    pub fn cpu_name() -> Option<String> {
        sysctl("machdep.cpu.brand_string")
    }

    /// The models run on the processor on a Mac so far, so its graphics part is not asked about.
    pub fn gpus() -> Vec<Gpu> {
        Vec::new()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::{parse_meminfo, Gpu, Vendor};

    pub(super) use super::unix_disk_free as disk_free;

    pub fn memory() -> (u64, u64) {
        std::fs::read_to_string("/proc/meminfo")
            .map(|t| parse_meminfo(&t))
            .unwrap_or((0, 0))
    }

    pub fn has_battery() -> bool {
        std::fs::read_dir("/sys/class/power_supply")
            .map(|d| {
                d.flatten().any(|e| {
                    std::fs::read_to_string(e.path().join("type")).is_ok_and(|t| t.trim() == "Battery")
                })
            })
            .unwrap_or(false)
    }

    pub fn cpu_name() -> Option<String> {
        let t = std::fs::read_to_string("/proc/cpuinfo").ok()?;
        t.lines()
            .find(|l| l.starts_with("model name"))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().to_string())
    }

    /// The cards the kernel shows: maker from the PCI id, memory where the driver tells it (AMD).
    pub fn gpus() -> Vec<Gpu> {
        let Ok(dir) = std::fs::read_dir("/sys/class/drm") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("card") || name.contains('-') {
                continue;
            }
            let dev = e.path().join("device");
            let Ok(vendor) = std::fs::read_to_string(dev.join("vendor")) else {
                continue;
            };
            let v = Vendor::guess("", Some(vendor.trim()));
            let vram_mb = std::fs::read_to_string(dev.join("mem_info_vram_total"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .map_or(0, |b| b / (1024 * 1024));
            let label = match v {
                Vendor::Nvidia => "NVIDIA",
                Vendor::Amd => "AMD Radeon",
                Vendor::Intel => "Intel graphics",
                _ => "graphics",
            };
            out.push(Gpu {
                name: label.to_string(),
                vendor: v,
                vram_mb,
                compute: None,
                driver: None,
            });
        }
        out
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    use std::path::Path;

    use super::Gpu;

    pub fn memory() -> (u64, u64) {
        (0, 0)
    }
    pub fn has_battery() -> bool {
        false
    }
    pub fn disk_free(_: &Path) -> Option<u64> {
        None
    }
    pub fn cpu_name() -> Option<String> {
        None
    }
    pub fn gpus() -> Vec<Gpu> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REG: &str = r"
HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000
    DriverDesc    REG_SZ    NVIDIA GeForce GTX 1070
    MatchingDeviceId    REG_SZ    pci\ven_10de&dev_1b81
    HardwareInformation.qwMemorySize    REG_QWORD    0x200000000
    HardwareInformation.MemorySize    REG_BINARY    00000080

HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000\Settings
    Device Description    REG_SZ    x

HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0001
    DriverDesc    REG_SZ    Intel(R) Arc(TM) 130T GPU (16GB)
    MatchingDeviceId    REG_SZ    PCI\VEN_8086&DEV_7D51
    HardwareInformation.MemorySize    REG_DWORD    0x8000000

HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0002
    DriverDesc    REG_SZ    Microsoft Basic Display Adapter
";

    #[test]
    fn display_adapters_from_the_registry() {
        let g = parse_reg_gpus(REG);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "NVIDIA GeForce GTX 1070");
        assert_eq!(g[0].vendor, Vendor::Nvidia);
        assert_eq!(g[0].vram_mb, 8192);
        assert!(g[0].discrete());
        assert_eq!(g[1].vendor, Vendor::Intel);
        assert_eq!(g[1].vram_mb, 128);
        assert!(!g[1].discrete());
    }

    #[test]
    fn nvidia_smi_lines_and_merge() {
        let n = parse_nvidia_smi("NVIDIA GeForce GTX 1070, 8192, 582.78, 6.1\n");
        assert_eq!(n[0].compute, Some((6, 1)));
        assert_eq!(n[0].driver.as_deref(), Some("582.78"));
        let old = parse_nvidia_smi("NVIDIA GeForce GTX 1070, 8192, 566.36\n");
        assert_eq!(old[0].compute, None);
        let mut gpus = parse_reg_gpus(REG);
        merge_nvidia(&mut gpus, n);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus.iter().filter(|g| g.vendor == Vendor::Nvidia).count(), 1);
        assert!(gpus.iter().any(|g| g.compute == Some((6, 1))));
    }

    #[test]
    fn vm_stat_of_a_mac_in_mib() {
        let text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:      6400.\nPages active:   99999.\n\
                    Pages inactive:      6400.\nPages speculative:   64.\nPages wired down:  5.\nPages purgeable:   0.\n";
        assert_eq!(parse_vm_stat(text), 201);
    }

    #[test]
    fn this_device_says_how_much_memory_it_has() {
        let p = Probe::detect(&std::env::temp_dir());
        assert!(p.ram_mb >= 512 && p.ram_free_mb > 0 && p.ram_free_mb <= p.ram_mb, "{} of {}", p.ram_free_mb, p.ram_mb);
        assert!(p.disk_free_mb.is_some_and(|m| m > 0));
        assert!(!p.cpu.is_empty());
    }

    #[test]
    fn meminfo_in_mib() {
        let (t, f) = parse_meminfo("MemTotal:       16384000 kB\nMemFree: 1 kB\nMemAvailable:    8192000 kB\n");
        assert_eq!((t, f), (16000, 8000));
    }

    #[test]
    fn fingerprint_follows_hardware_not_name_or_free_memory() {
        let a = Probe::detect(Path::new("."));
        let mut b = a.clone();
        b.machine = "інше-ім'я".into();
        b.ram_free_mb += 300;
        b.disk_free_mb = Some(1);
        assert_eq!(a.fingerprint(), b.fingerprint());
        b.gpus.push(Gpu {
            name: "NVIDIA GeForce RTX 3060".into(),
            vendor: Vendor::Nvidia,
            vram_mb: 12288,
            compute: Some((8, 6)),
            driver: None,
        });
        assert_ne!(a.fingerprint(), b.fingerprint());
        assert_eq!(Probe::from_json(&a.to_json()), a);
    }
}
