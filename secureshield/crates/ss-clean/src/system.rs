//! Resource monitor, one-click Boost and Do-Not-Disturb.
//!
//! * The monitor samples CPU, memory, per-process disk I/O and total
//!   network throughput. Per-app network use is not available without a
//!   kernel component and is not shown.
//! * Boost asks Windows to trim the working sets of the user's own large
//!   processes (memory returns on demand; nothing is closed) and lists
//!   enabled high-impact startup items as suggestions. There is no registry
//!   "cleaning".
//! * Do-Not-Disturb: off, on, or automatic while a full-screen app, game or
//!   presentation is running.

use serde::Serialize;
use sysinfo::{Networks, ProcessRefreshKind, ProcessesToUpdate, System};

/// One process in a sample.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proc {
    /// Process id.
    pub pid: u32,
    /// Executable name.
    pub name: String,
    /// CPU % (of one core; may exceed 100 on several cores).
    pub cpu: f32,
    /// Resident memory bytes.
    pub memory: u64,
    /// Disk bytes read + written per second.
    pub disk: u64,
}

/// A resource sample.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sample {
    /// Total CPU %.
    pub cpu: f32,
    /// Memory used.
    pub mem_used: u64,
    /// Memory total.
    pub mem_total: u64,
    /// Network received per second (all adapters).
    pub net_rx: u64,
    /// Network sent per second.
    pub net_tx: u64,
    /// Top processes by CPU, then memory.
    pub top: Vec<Proc>,
}

/// Sort order for [`Sample::top`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    /// CPU.
    Cpu,
    /// Memory.
    Memory,
    /// Disk I/O.
    Disk,
}

/// Samples resources; keep one alive and call [`ResourceMonitor::sample`]
/// periodically (rates and CPU need two samples).
pub struct ResourceMonitor {
    sys: System,
    nets: Networks,
    last: std::time::Instant,
}

impl Default for ResourceMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceMonitor {
    /// Start monitoring.
    pub fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind());
        Self {
            sys,
            nets: Networks::new_with_refreshed_list(),
            last: std::time::Instant::now(),
        }
    }

    /// Take a sample with the `n` top processes.
    pub fn sample(&mut self, n: usize, by: SortBy) -> Sample {
        let secs = self.last.elapsed().as_secs_f64().max(0.001);
        self.last = std::time::Instant::now();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind());
        self.nets.refresh(true);
        let rate = |b: u64| {
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let r = (b as f64 / secs) as u64;
            r
        };
        let (rx, tx) = self
            .nets
            .values()
            .fold((0, 0), |(r, t), d| (r + d.received(), t + d.transmitted()));
        let mut top: Vec<Proc> = self
            .sys
            .processes()
            .iter()
            .filter(|(_, p)| p.thread_kind().is_none())
            .map(|(pid, p)| {
                let du = p.disk_usage();
                Proc {
                    pid: pid.as_u32(),
                    name: p.name().to_string_lossy().into_owned(),
                    cpu: p.cpu_usage(),
                    memory: p.memory(),
                    disk: rate(du.read_bytes + du.written_bytes),
                }
            })
            .collect();
        match by {
            SortBy::Cpu => top.sort_by(|a, b| {
                b.cpu
                    .total_cmp(&a.cpu)
                    .then_with(|| b.memory.cmp(&a.memory))
            }),
            SortBy::Memory => top.sort_by_key(|p| std::cmp::Reverse(p.memory)),
            SortBy::Disk => {
                top.sort_by(|a, b| b.disk.cmp(&a.disk).then_with(|| b.cpu.total_cmp(&a.cpu)));
            }
        }
        top.truncate(n);
        Sample {
            cpu: self.sys.global_cpu_usage(),
            mem_used: self.sys.used_memory(),
            mem_total: self.sys.total_memory(),
            net_rx: rate(rx),
            net_tx: rate(tx),
            top,
        }
    }

    /// Processes of the current user using at least `min_memory` bytes
    /// (excluding this process).
    pub fn own_large_processes(&mut self, min_memory: u64) -> Vec<u32> {
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind());
        let me = sysinfo::get_current_pid().ok();
        let my_user = me
            .and_then(|p| self.sys.process(p))
            .and_then(|p| p.user_id().cloned());
        self.sys
            .processes()
            .iter()
            .filter(|(pid, p)| {
                Some(**pid) != me
                    && p.thread_kind().is_none()
                    && p.memory() >= min_memory
                    && my_user.is_some()
                    && p.user_id() == my_user.as_ref()
            })
            .map(|(pid, _)| pid.as_u32())
            .collect()
    }
}

fn proc_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_disk_usage()
        .with_user(sysinfo::UpdateKind::OnlyIfNotSet)
}

/// Result of Boost.
#[derive(Debug, Clone, Serialize)]
pub struct BoostReport {
    /// Processes trimmed (`None` where unsupported).
    pub trimmed: Option<usize>,
    /// Working-set bytes released.
    pub freed_bytes: u64,
    /// Enabled startup items with high or medium impact.
    pub suggestions: Vec<crate::startup::Item>,
}

/// One-click Boost: trim the user's processes over 50 MB and suggest
/// startup items to disable.
pub fn boost() -> BoostReport {
    let mut m = ResourceMonitor::new();
    let pids = m.own_large_processes(50 * 1_048_576);
    let trim = ss_platform::perf::trim_working_sets(&pids);
    BoostReport {
        trimmed: trim.map(|t| t.trimmed),
        freed_bytes: trim.map_or(0, |t| t.freed_bytes),
        suggestions: startup_suggestions(crate::startup::list()),
    }
}

/// Enabled items with at least medium impact, highest first.
pub fn startup_suggestions(items: Vec<crate::startup::Item>) -> Vec<crate::startup::Item> {
    use crate::startup::Impact;
    let mut v: Vec<_> = items
        .into_iter()
        .filter(|i| i.enabled && i.impact >= Impact::Medium)
        .collect();
    v.sort_by(|a, b| b.impact.cmp(&a.impact).then_with(|| a.name.cmp(&b.name)));
    v
}

/// Do-Not-Disturb setting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DndMode {
    /// Notifications always shown.
    Off,
    /// Silenced while a full-screen app, game or presentation runs.
    #[default]
    Auto,
    /// Always silenced.
    On,
}

impl DndMode {
    /// Stable key.
    pub fn key(self) -> &'static str {
        match self {
            DndMode::Off => "off",
            DndMode::Auto => "auto",
            DndMode::On => "on",
        }
    }

    /// Parse a key.
    pub fn from_key(k: &str) -> Option<Self> {
        [DndMode::Off, DndMode::Auto, DndMode::On]
            .into_iter()
            .find(|m| m.key() == k)
    }

    /// Silence now, given the detector's answer (`None` = cannot tell).
    pub fn silenced_with(self, busy: Option<bool>) -> bool {
        match self {
            DndMode::Off => false,
            DndMode::On => true,
            DndMode::Auto => busy.unwrap_or(false),
        }
    }

    /// Silence now.
    pub fn silenced(self) -> bool {
        self.silenced_with(ss_platform::perf::quiet_time())
    }

    /// The setting file in the user folder.
    pub fn path() -> std::path::PathBuf {
        crate::user_dir().join("dnd.json")
    }

    /// Load from `path`; missing or unreadable = [`DndMode::Auto`].
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| {
                let v: serde_json::Value = serde_json::from_str(&t).ok()?;
                Self::from_key(v.get("mode")?.as_str()?)
            })
            .unwrap_or_default()
    }

    /// Save to `path`.
    ///
    /// # Errors
    /// I/O.
    pub fn save(self, path: &std::path::Path) -> crate::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, format!("{{\"mode\":\"{}\"}}\n", self.key()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::startup::{Impact, Item, Location};

    #[test]
    fn monitor_samples() {
        let mut m = ResourceMonitor::default();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let s = m.sample(5, SortBy::Cpu);
        assert!(s.mem_total > 0 && s.mem_used <= s.mem_total);
        assert!(!s.top.is_empty() && s.top.len() <= 5);
        let s = m.sample(3, SortBy::Memory);
        assert!(s.top.windows(2).all(|w| w[0].memory >= w[1].memory));
        let s = m.sample(3, SortBy::Disk);
        assert!(s.top.windows(2).all(|w| w[0].disk >= w[1].disk));
        // This test process is excluded; threshold 0 still finds siblings or none.
        let me = std::process::id();
        assert!(!m.own_large_processes(0).contains(&me));
        assert_eq!(m.own_large_processes(u64::MAX), Vec::<u32>::new());
    }

    #[test]
    fn boost_and_suggestions() {
        let item = |name: &str, enabled, impact| Item {
            id: format!("run_user:{name}"),
            name: name.into(),
            command: String::new(),
            program: None,
            location: Location::RunUser,
            enabled,
            impact,
        };
        let s = startup_suggestions(vec![
            item("low", true, Impact::Low),
            item("med", true, Impact::Medium),
            item("high", true, Impact::High),
            item("off", false, Impact::High),
            item("unk", true, Impact::Unknown),
        ]);
        let names: Vec<_> = s.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["high", "med"]);
        let r = boost();
        assert_eq!(r.trimmed.is_some(), cfg!(windows));
    }

    #[test]
    fn dnd_modes() {
        assert!(!DndMode::Off.silenced_with(Some(true)));
        assert!(DndMode::On.silenced_with(None));
        assert!(DndMode::Auto.silenced_with(Some(true)));
        assert!(!DndMode::Auto.silenced_with(None));
        assert_eq!(DndMode::default(), DndMode::Auto);
        for m in [DndMode::Off, DndMode::Auto, DndMode::On] {
            assert_eq!(DndMode::from_key(m.key()), Some(m));
        }
        assert_eq!(DndMode::from_key("x"), None);
        let _ = DndMode::Auto.silenced();
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x/dnd.json");
        assert_eq!(DndMode::load(&p), DndMode::Auto);
        DndMode::On.save(&p).unwrap();
        assert_eq!(DndMode::load(&p), DndMode::On);
        std::fs::write(&p, "{bad").unwrap();
        assert_eq!(DndMode::load(&p), DndMode::Auto);
        assert!(DndMode::path().ends_with("dnd.json"));
    }
}
