use crate::protocol::StatsPayload;
use sysinfo::{Disks, System};

/// Collects lightweight system telemetry on demand.
/// Does NOT touch NVML or spawn `nvidia-smi`, so the RTX 3050 dGPU is never woken up.
pub fn collect_stats(now_ms: i64) -> StatsPayload {
    let mut sys = System::new();
    sys.refresh_cpu_usage();
    sys.refresh_memory();

    let cpu_percent = sys.global_cpu_usage();
    let ram_total_mb = sys.total_memory() / (1024 * 1024);
    let ram_used_mb = sys.used_memory() / (1024 * 1024);
    let uptime_secs = System::uptime();

    let disks = Disks::new_with_refreshed_list();
    let (mut disk_total_b, mut disk_avail_b) = (0u64, 0u64);
    for d in disks.list() {
        disk_total_b = disk_total_b.saturating_add(d.total_space());
        disk_avail_b = disk_avail_b.saturating_add(d.available_space());
    }
    let disk_used_gb = disk_total_b.saturating_sub(disk_avail_b) / (1024 * 1024 * 1024);
    let disk_total_gb = disk_total_b / (1024 * 1024 * 1024);

    let (battery_percent, battery_charging) = read_battery_status();

    StatsPayload {
        pc_ts_ms: now_ms,
        cpu_percent,
        ram_used_mb,
        ram_total_mb,
        disk_used_gb,
        disk_total_gb,
        battery_percent,
        battery_charging,
        uptime_secs,
        dgpu_status: "idle_safe (NVML skipped)".to_string(),
    }
}

#[cfg(target_os = "windows")]
fn read_battery_status() -> (Option<u8>, Option<bool>) {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    unsafe {
        let mut status = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut status).is_ok() && status.BatteryLifePercent <= 100 {
            return (Some(status.BatteryLifePercent), Some(status.ACLineStatus != 0));
        }
    }
    (None, None)
}

#[cfg(not(target_os = "windows"))]
fn read_battery_status() -> (Option<u8>, Option<bool>) {
    (None, None)
}
