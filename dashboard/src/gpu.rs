//! NVIDIA GPU figures, read through NVML. The library is loaded when the
//! dashboard starts, so machines without it still work.
use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor, enums::device::UsedGpuMemory};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Serialize)]
pub struct Gpu {
    pub name: String,
    pub percent: Option<u32>,
    pub memory_bytes: u64,
    pub memory_total_bytes: u64,
    pub temperature: Option<u32>,
}

/// What one process takes from the GPUs.
#[derive(Clone, Copy, Default)]
pub struct Process {
    pub memory_bytes: u64,
    /// Not every driver and card reports this per process.
    pub percent: Option<u32>,
}

/// What the processes of one container take together.
#[derive(Debug, PartialEq, Serialize)]
pub struct Share {
    pub memory_bytes: u64,
    pub percent: Option<u32>,
}

#[derive(Default)]
pub struct Snapshot {
    pub gpus: Vec<Gpu>,
    /// Host PID -> use.
    pub processes: HashMap<u32, Process>,
}

pub fn snapshot(nvml: &Nvml) -> Snapshot {
    let mut found = Snapshot::default();
    for index in 0..nvml.device_count().unwrap_or(0) {
        let Ok(device) = nvml.device_by_index(index) else { continue };
        let memory = device.memory_info().ok();
        found.gpus.push(Gpu {
            name: device.name().unwrap_or_else(|_| format!("GPU {index}")),
            percent: device.utilization_rates().ok().map(|u| u.gpu),
            memory_bytes: memory.as_ref().map_or(0, |m| m.used),
            memory_total_bytes: memory.as_ref().map_or(0, |m| m.total),
            temperature: device.temperature(TemperatureSensor::Gpu).ok(),
        });

        // A process can be in both lists, with the same memory figure.
        let mut here = HashMap::new();
        let compute = device.running_compute_processes().unwrap_or_default();
        let graphics = device.running_graphics_processes().unwrap_or_default();
        for p in compute.into_iter().chain(graphics) {
            let bytes = match p.used_gpu_memory {
                UsedGpuMemory::Used(bytes) => bytes,
                UsedGpuMemory::Unavailable => 0,
            };
            here.insert(p.pid, bytes);
        }
        // Keep the latest sample of each process. Errors when there is none.
        let mut samples = device.process_utilization_stats(None).unwrap_or_default();
        samples.sort_by_key(|s| s.timestamp);
        let percent: HashMap<u32, u32> = samples.iter().map(|s| (s.pid, s.sm_util)).collect();

        for (pid, bytes) in here {
            let total = found.processes.entry(pid).or_default();
            total.memory_bytes += bytes;
            if let Some(p) = percent.get(&pid) {
                total.percent = Some(total.percent.unwrap_or(0) + p);
            }
        }
    }
    found
}

/// The GPU use of the given processes, `None` if none of them is on a GPU.
pub fn share(processes: &HashMap<u32, Process>, pids: &[u32]) -> Option<Share> {
    pids.iter().filter_map(|pid| processes.get(pid)).fold(None, |sum, p| {
        let sum = sum.unwrap_or(Share { memory_bytes: 0, percent: None });
        Some(Share {
            memory_bytes: sum.memory_bytes + p.memory_bytes,
            percent: match (sum.percent, p.percent) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
            },
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_up_the_processes_of_a_container() {
        let processes = HashMap::from([
            (10, Process { memory_bytes: 100, percent: Some(5) }),
            (11, Process { memory_bytes: 50, percent: None }),
            (99, Process { memory_bytes: 7, percent: Some(90) }), // someone else's
        ]);
        assert_eq!(share(&processes, &[10, 11, 12]), Some(Share { memory_bytes: 150, percent: Some(5) }));
        assert_eq!(share(&processes, &[12]), None);
    }
}
