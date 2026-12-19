use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Cpu {
    /// user + system, 0–100
    pub usage: f64,
    pub user: f64,
    pub system: f64,
    pub idle: f64,
    pub history: Vec<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Gpu {
    /// -1 when the driver says nothing
    pub usage: f64,
    pub model: String,
    pub cores: i64,
    pub history: Vec<f64>,
}

/// Memory is in bytes, split the way Activity Monitor splits it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Memory {
    pub total: u64,
    pub used: u64,
    pub app: u64,
    pub wired: u64,
    pub compressed: u64,
    pub swap: u64,
    pub history: Vec<MemPoint>,
}

impl Memory {
    pub fn usage(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        self.used as f64 / self.total as f64 * 100.0
    }
}

/// One sample of Memory's three stacked layers, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct MemPoint {
    pub app: u64,
    pub wired: u64,
    pub compressed: u64,
}

/// One process's physical memory footprint in bytes.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProcessMemory {
    pub pid: i32,
    pub name: String,
    pub memory: u64,
}

/// An application and the processes attributed to it, ordered by memory descending.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AppMemory {
    pub name: String,
    pub memory: u64,
    pub processes: Vec<ProcessMemory>,
}

/// The per-application memory breakdown at a point in time.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDetail {
    pub memory: Memory,
    pub apps: Vec<AppMemory>,
    pub unattributed: Vec<ProcessMemory>,
    pub unattributed_memory: u64,
    pub at: i64,
}

/// The startup data volume's capacity in bytes. Total is zero when
/// unavailable. Used includes space unavailable to the current user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Disk {
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

impl Disk {
    pub fn usage(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        self.used as f64 / self.total as f64 * 100.0
    }
}

/// Aggregate physical-interface throughput in bytes per second.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Network {
    pub down: f64,
    pub up: f64,
    pub history: Vec<NetPoint>,
}

/// One sample of download and upload throughput in bytes per second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct NetPoint {
    pub down: f64,
    pub up: f64,
}

/// The shared read model for the tray and panel.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub cpu: Cpu,
    pub gpu: Gpu,
    pub memory: Memory,
    pub disk: Disk,
    pub network: Network,
    pub at: i64,
    /// The sample times (Unix milliseconds) shared by CPU, GPU and network history.
    pub load_history_at: Vec<i64>,
}
