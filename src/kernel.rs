use crate::state::KernelExtStatus;
use std::fs;
use std::path::Path;

/// Reads the sched_ext state from sysfs.
pub fn read_kernel_status() -> KernelExtStatus {
    let base = Path::new("/sys/kernel/sched_ext");
    if !base.exists() {
        return KernelExtStatus {
            state: "unsupported (no /sys/kernel/sched_ext)".into(),
            root_ops: "none".into(),
            switch_all: false,
        };
    }

    let state = fs::read_to_string(base.join("state"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into());

    let root_ops = fs::read_to_string(base.join("root/ops"))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "none".into());

    let switch_all = fs::read_to_string(base.join("switch_all"))
        .map(|s| s.trim() == "1")
        .unwrap_or(false);

    KernelExtStatus {
        state,
        root_ops,
        switch_all,
    }
}

/// Describes how the kernel disagrees with the scheduler the loader reports (`None` if nothing
/// is running according to the loader). Returns `None` when they agree or it cannot be told.
pub fn mismatch(loader: Option<&str>, status: &KernelExtStatus) -> Option<String> {
    // Other states are passing ones, or mean the kernel could not be read.
    match (loader, status.state.as_str()) {
        (Some(name), "disabled") => Some(format!(
            "scx_loader reports {name}, but the kernel is not running it. It may have crashed \
             or been ejected. See: journalctl -u scx_loader"
        )),
        (None, "enabled") => Some(format!(
            "The kernel is running \"{}\", but scx_loader reports no scheduler. It was probably \
             started outside the loader.",
            status.root_ops
        )),
        (Some(name), "enabled") => {
            // Schedulers register as their name without "scx_", sometimes with a suffix.
            let base = name.strip_prefix("scx_").unwrap_or(name);
            let ops = status.root_ops.as_str();
            (ops != "none" && !ops.contains(base)).then(|| {
                format!("scx_loader reports {name}, but the kernel is running \"{ops}\".")
            })
        }
        _ => None,
    }
}

/// The contents of `cpufreq/<file>` for every CPU that has it.
fn cpufreq_values(file: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir("/sys/devices/system/cpu") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .strip_prefix("cpu")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .filter_map(|entry| fs::read_to_string(entry.path().join("cpufreq").join(file)).ok())
        .collect()
}

/// Every governor some CPU can use; empty without cpufreq.
pub fn available_governors() -> Vec<String> {
    let mut governors: Vec<String> = cpufreq_values("scaling_available_governors")
        .iter()
        .flat_map(|line| line.split_whitespace())
        .map(str::to_string)
        .collect();
    governors.sort();
    governors.dedup();
    governors
}

/// Whether every CPU that has cpufreq uses the `wanted` governor; `None` without cpufreq.
pub fn governor_is(wanted: &str) -> Option<bool> {
    let current = cpufreq_values("scaling_governor");
    (!current.is_empty()).then(|| current.iter().all(|g| g.trim() == wanted))
}