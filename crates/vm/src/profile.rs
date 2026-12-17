//! Opt-in counters shared by the native CLI and embedding hosts.
use std::time::Duration;

/// Cumulative measurements since profiling was enabled on a VM.
///
/// Heap growth counts successful backing-pool capacity increases. It counts
/// each metadata pool separately and excludes host allocations and adopted
/// buffers. Timings are elapsed wall time. GC is reported separately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub calls: u64,
    pub failed_calls: u64,
    pub execution_time: Duration,
    pub heap_growths: u64,
    pub heap_growth_bytes: u64,
    pub heap_growth_time: Duration,
    pub collections: u64,
    pub collection_time: Duration,
}
