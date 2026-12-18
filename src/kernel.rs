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