//! Resource readings use Unix seconds, tenths of a percent and MiB.
//! Missing counters are distinct from observed zeroes.
use serde::{Deserialize, Serialize};

pub const CPU: usize = 0;
pub const MEMORY: usize = 1;
pub const DISK: usize = 2;
pub const SWAP: usize = 3;
pub const STALL: usize = 4;
pub const BUILD: usize = 5;
pub const CACHE: usize = 6;
pub const LOAD: usize = 7;
pub const METRICS: usize = 8;
pub const RANGES: [u32; 5] = [3600, 21600, 86400, 604800, 2592000];
pub const STEPS: [u32; 5] = [5, 30, 120, 900, 3600];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Sample {
    pub at: i64,
    pub values: [Option<u32>; METRICS],
    pub memory: Option<u32>,
    pub mac: bool,
    pub disk: Option<u32>,
    pub cache: Option<u32>,
    pub high: Option<u32>,
    pub limit: Option<u32>,
    pub reserve: Option<u32>,
    pub uptime: Option<u64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Process {
    pub name: String,
    pub cpu: Option<u32>,
    pub mib: u32,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Processes {
    pub rows: Vec<Process>,
    pub partial: bool,
}
/// Bucket start and [minimum, weighted average, maximum] per metric.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Point(pub i64, pub [Option<[u32; 3]>; METRICS]);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Started,
    Upgrade,
    Reboot,
    Disk,
    Memory,
    Throttle,
    BuildPressure,
    Oom,
    DiskRecovered,
    MemoryRecovered,
    BuildRecovered,
}
impl Kind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Started => "Server started",
            Self::Upgrade => "Server upgraded",
            Self::Reboot => "Host restarted",
            Self::Disk => "Low disk space",
            Self::Memory => "Memory pressure",
            Self::Throttle => "Build throttled",
            Self::Oom => "Out of memory kill",
            Self::BuildPressure => "Sustained build throttling",
            Self::DiskRecovered => "Disk space recovered",
            Self::MemoryRecovered => "Memory pressure cleared",
            Self::BuildRecovered => "Build throttling cleared",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub at: i64,
    pub kind: Kind,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub points: Vec<Point>,
    pub events: Vec<Event>,
    pub truncated: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub sample: Sample,
    pub history: Option<History>,
    pub processes: Option<Processes>,
    pub warnings: Vec<Kind>,
    pub recording: bool,
}
