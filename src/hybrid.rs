//! Hybrid CPU topology detection (Intel Performance / Efficiency cores) for background workers.
//!
//! On hybrid x86 CPUs (Intel 12th gen and newer) Windows exposes an `EfficiencyClass` for every
//! physical core through `GetLogicalProcessorInformationEx`. A higher class means more
//! performance and less efficiency (P-cores); a lower class means efficiency cores (E-cores).
//! The game thread, input and rendering need the P-cores, so the chunk-meshing pool places its
//! background workers on the E-cores instead (see `world::mesher`).
//!
//! Everything here degrades gracefully: on homogeneous CPUs, non-Windows platforms, 32-bit
//! builds or multi-processor-group systems the helpers return no plan and callers keep their
//! previous behaviour.

/// A physical core as reported by the operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreInfo {
    /// Relative performance/power class: higher = faster core (P-core), lower = E-core.
    pub efficiency_class: u8,
    /// Logical processor affinity mask within processor group 0.
    pub affinity: usize,
    /// True when the core has more than one logical processor (SMT / Hyper-Threading).
    pub smt: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topology {
    pub cores: Vec<CoreInfo>,
}

impl Topology {
    /// Affinity masks of the efficiency (E) cores, one mask per physical core. Empty when the
    /// CPU is homogeneous (every core shares one efficiency class), which is the normal case
    /// on non-hybrid CPUs.
    pub fn efficiency_core_masks(&self) -> Vec<usize> {
        let Some(max_class) = self.cores.iter().map(|c| c.efficiency_class).max() else {
            return Vec::new();
        };
        let Some(min_class) = self.cores.iter().map(|c| c.efficiency_class).min() else {
            return Vec::new();
        };
        if min_class == max_class {
            return Vec::new();
        }
        // Per Win32 docs a higher EfficiencyClass means more performance and less efficiency,
        // so the cores below the highest class are the E-cores.
        self.cores
            .iter()
            .filter(|c| c.efficiency_class < max_class)
            .map(|c| c.affinity)
            .collect()
    }

    /// True when the CPU reports at least two core efficiency classes (e.g. Intel P + E cores).
    pub fn is_hybrid(&self) -> bool {
        !self.efficiency_core_masks().is_empty()
    }

    /// Chooses placement for a background worker pool of `requested` threads.
    ///
    /// - Hybrid CPUs (Intel 12th gen+): one worker per E-core, pinned there, so the P-cores
    ///   stay free for the game/render thread.
    /// - Homogeneous CPUs with at least two physical cores (e.g. 2C/4T Tiger Lake): one worker
    ///   per physical core except the first, pinned to that core, so the game thread keeps a
    ///   core of its own instead of oversubscribing a low-core-count chip.
    /// - Single-core or unknown topology: `requested` unpinned workers (previous behaviour).
    pub fn worker_slots(&self, requested: usize, max_workers: usize) -> Vec<WorkerSlot> {
        let max_workers = max_workers.max(1);
        let e_cores = self.efficiency_core_masks();
        if !e_cores.is_empty() {
            return e_cores
                .into_iter()
                .take(max_workers)
                .map(|affinity| WorkerSlot { affinity: Some(affinity), e_core: true })
                .collect();
        }
        if self.cores.len() >= 2 {
            return self
                .cores
                .iter()
                .skip(1)
                .take(max_workers)
                .map(|c| WorkerSlot { affinity: Some(c.affinity), e_core: false })
                .collect();
        }
        vec![WorkerSlot { affinity: None, e_core: false }; requested.max(1)]
    }
}

/// Where one background worker should run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerSlot {
    /// Affinity mask within processor group 0; `None` leaves placement to the OS.
    pub affinity: Option<usize>,
    /// True when the slot is a hardware efficiency core (Intel E-core).
    pub e_core: bool,
}

/// `LOGICAL_PROCESSOR_RELATIONSHIP::RelationProcessorCore`.
const RELATION_PROCESSOR_CORE: u32 = 0;
/// Size of one `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` entry for a single-group core on
/// 64-bit Windows: 4 (relationship) + 4 (size) + 1 (flags) + 1 (efficiency class) + 22
/// (relative performance/efficiency + reserved) + 2 (group count) + 8 (affinity mask) + 2
/// (group number) + 6 (reserved) = 48 bytes.
const CORE_ENTRY_LEN: usize = 48;

fn u16_at(buf: &[u8], off: usize) -> Option<u16> {
    let b = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(buf: &[u8], off: usize) -> Option<u32> {
    let b = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(buf: &[u8], off: usize) -> Option<u64> {
    let b = buf.get(off..off + 8)?;
    Some(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

/// Parses the buffer filled by `GetLogicalProcessorInformationEx(RelationProcessorCore, ...)`.
/// Returns `None` when the buffer is malformed or spans several processor groups, in which case
/// per-thread affinity masks are not portable and callers should not pin workers.
pub(crate) fn parse_processor_cores(buf: &[u8]) -> Option<Vec<CoreInfo>> {
    let mut cores = Vec::new();
    let mut off = 0usize;
    while off + 8 <= buf.len() {
        let relationship = u32_at(buf, off)?;
        let size = u32_at(buf, off + 4)? as usize;
        if size < CORE_ENTRY_LEN || off + size > buf.len() {
            return None;
        }
        if relationship == RELATION_PROCESSOR_CORE {
            // PROCESSOR_RELATIONSHIP: Flags (byte 8), EfficiencyClass (byte 9), GroupCount
            // (byte 30), then GROUP_AFFINITY[] starting at byte 32 (64-bit builds).
            let flags = buf[off + 8];
            let efficiency_class = buf[off + 9];
            let group_count = u16_at(buf, off + 30)? as usize;
            if group_count != 1 {
                return None;
            }
            let affinity = u64_at(buf, off + 32)?;
            let group = u16_at(buf, off + 40)?;
            if group != 0 || affinity == 0 {
                return None;
            }
            cores.push(CoreInfo {
                efficiency_class,
                affinity: affinity as usize,
                smt: flags & 1 != 0,
            });
        }
        off += size;
    }
    if off != buf.len() || cores.is_empty() {
        return None;
    }
    Some(cores)
}

/// Reads the physical core topology of the current machine.
#[cfg(windows)]
pub fn detect() -> Topology {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalProcessorInformationEx(relationship: u32, buffer: *mut c_void, returned_length: *mut u32) -> i32;
    }

    // The 64-bit entry layout is assumed; 32-bit builds keep the default (no pinning).
    if std::mem::size_of::<usize>() != 8 {
        return Topology::default();
    }
    // Query the required buffer size first (returns ERROR_INSUFFICIENT_BUFFER).
    let mut len: u32 = 0;
    unsafe {
        GetLogicalProcessorInformationEx(RELATION_PROCESSOR_CORE, std::ptr::null_mut(), &mut len);
    }
    if len == 0 {
        return Topology::default();
    }
    for _ in 0..3 {
        // Slack for processors that come online between the size query and the read.
        let mut buf = vec![0u8; len as usize + 256];
        let mut got = buf.len() as u32;
        let ok = unsafe {
            GetLogicalProcessorInformationEx(RELATION_PROCESSOR_CORE, buf.as_mut_ptr() as *mut c_void, &mut got)
        };
        if ok != 0 {
            let cores = parse_processor_cores(&buf[..got as usize]).unwrap_or_default();
            return Topology { cores };
        }
        const ERROR_INSUFFICIENT_BUFFER: i32 = 122;
        match std::io::Error::last_os_error().raw_os_error() {
            Some(ERROR_INSUFFICIENT_BUFFER) => len = got.max(len),
            _ => break,
        }
    }
    Topology::default()
}

/// Reads the physical core topology of the current machine.
#[cfg(not(windows))]
pub fn detect() -> Topology {
    Topology::default()
}

/// Pins the calling thread to the given core (affinity mask in processor group 0) and lowers
/// its scheduling priority so background chunk meshing never competes with the game/render
/// thread for a performance core. Returns `true` when the affinity was applied.
#[cfg(windows)]
pub fn pin_worker_thread(affinity: usize) -> bool {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn SetThreadAffinityMask(thread: *mut c_void, affinity_mask: usize) -> usize;
        fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    }
    const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
    unsafe {
        let thread = GetCurrentThread();
        if SetThreadAffinityMask(thread, affinity) == 0 {
            return false;
        }
        let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
        true
    }
}

/// No-op on platforms without the Win32 scheduling APIs.
#[cfg(not(windows))]
pub fn pin_worker_thread(_affinity: usize) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds one `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` core entry (64-bit layout).
    fn core_entry(class: u8, smt: bool, mask: u64, group: u16) -> [u8; CORE_ENTRY_LEN] {
        let mut e = [0u8; CORE_ENTRY_LEN];
        e[4..8].copy_from_slice(&(CORE_ENTRY_LEN as u32).to_le_bytes());
        e[8] = if smt { 1 } else { 0 };
        e[9] = class;
        e[30..32].copy_from_slice(&1u16.to_le_bytes());
        e[32..40].copy_from_slice(&mask.to_le_bytes());
        e[40..42].copy_from_slice(&group.to_le_bytes());
        e
    }

    #[test]
    fn parses_hybrid_p_e_core_topology() {
        // Mirrors an i5-1334U: 2 P-cores with SMT (class 1) + 8 E-cores without SMT (class 0).
        let mut buf = Vec::new();
        buf.extend_from_slice(&core_entry(1, true, 0x3, 0));
        buf.extend_from_slice(&core_entry(1, true, 0xc, 0));
        for i in 0..8u64 {
            buf.extend_from_slice(&core_entry(0, false, 0x10 << i, 0));
        }
        let cores = parse_processor_cores(&buf).expect("valid buffer");
        assert_eq!(cores.len(), 10);
        let topo = Topology { cores };
        assert!(topo.is_hybrid());
        let e = topo.efficiency_core_masks();
        assert_eq!(e.len(), 8);
        assert_eq!(e[0], 0x10);
        assert_eq!(e[7], 0x800);
    }

    #[test]
    fn homogeneous_cpu_has_no_efficiency_cores() {
        let mut buf = Vec::new();
        for i in 0..4u64 {
            buf.extend_from_slice(&core_entry(0, true, 0x3 << (i * 2), 0));
        }
        let cores = parse_processor_cores(&buf).expect("valid buffer");
        let topo = Topology { cores };
        assert!(!topo.is_hybrid());
        assert!(topo.efficiency_core_masks().is_empty());
    }

    #[test]
    fn rejects_multigroup_buffers() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&core_entry(1, true, 0x3, 0));
        buf.extend_from_slice(&core_entry(0, false, 0x1, 1));
        assert!(parse_processor_cores(&buf).is_none());
    }

    #[test]
    fn rejects_truncated_buffers() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&core_entry(0, false, 0x1, 0));
        buf.truncate(CORE_ENTRY_LEN - 4);
        assert!(parse_processor_cores(&buf).is_none());
    }

    #[test]
    fn hybrid_worker_slots_use_every_e_core() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&core_entry(1, true, 0x3, 0));
        buf.extend_from_slice(&core_entry(1, true, 0xc, 0));
        for i in 0..8u64 {
            buf.extend_from_slice(&core_entry(0, false, 0x10 << i, 0));
        }
        let topo = Topology { cores: parse_processor_cores(&buf).unwrap() };
        let slots = topo.worker_slots(3, 8);
        assert_eq!(slots.len(), 8);
        assert!(slots.iter().all(|s| s.e_core && s.affinity.is_some()));
        assert_eq!(slots[0].affinity, Some(0x10));
        // Capped at max_workers.
        assert_eq!(topo.worker_slots(3, 4).len(), 4);
    }

    #[test]
    fn homogeneous_worker_slots_leave_the_first_core_for_the_game_thread() {
        // 2C/4T Tiger Lake (i3-1115G4): 3 workers would oversubscribe 2 cores; use 1 pinned
        // worker on the second physical core instead.
        let mut buf = Vec::new();
        buf.extend_from_slice(&core_entry(0, true, 0x3, 0));
        buf.extend_from_slice(&core_entry(0, true, 0xc, 0));
        let topo = Topology { cores: parse_processor_cores(&buf).unwrap() };
        let slots = topo.worker_slots(3, 8);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0], WorkerSlot { affinity: Some(0xc), e_core: false });

        // 4C/8T: 3 workers on cores 1..3.
        let mut buf = Vec::new();
        for i in 0..4u64 {
            buf.extend_from_slice(&core_entry(0, true, 0x3 << (i * 2), 0));
        }
        let topo = Topology { cores: parse_processor_cores(&buf).unwrap() };
        let slots = topo.worker_slots(7, 8);
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[0].affinity, Some(0xc));
        assert_eq!(slots[1].affinity, Some(0x30));
        assert_eq!(slots[2].affinity, Some(0xc0));
        assert!(slots.iter().all(|s| !s.e_core));
    }

    #[test]
    fn unknown_topology_falls_back_to_requested_unpinned_workers() {
        let slots = Topology::default().worker_slots(3, 8);
        assert_eq!(slots.len(), 3);
        assert!(slots.iter().all(|s| s.affinity.is_none() && !s.e_core));
        let single = Topology { cores: vec![CoreInfo { efficiency_class: 0, affinity: 0x3, smt: true }] };
        assert_eq!(single.worker_slots(2, 8), vec![WorkerSlot { affinity: None, e_core: false }; 2]);
    }
}
