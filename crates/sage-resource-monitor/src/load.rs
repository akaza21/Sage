//! Whether a computer has too little memory or processor time left for its work.

use sysinfo::{MemoryRefreshKind, RefreshKind, System};

const LOW_MEMORY: u64 = 5 * 1024 * 1024 * 1024;
const LOW_MEMORY_PERCENT: u64 = 5;
const BUSY_PERCENT: f32 = 95.0;
const WAITING_PER_CORE: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ComputerLoad {
    pub is_low_on_memory: bool,
    pub is_overloaded: bool,
}

impl ComputerLoad {
    pub fn is_calm(self) -> bool {
        self == Self::default()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LoadReading {
    pub memory_total: u64,
    pub memory_free: u64,
    pub cpu_percent: f32,
    pub cores: usize,
    /// Work that runs or waits for a core. `None` where the system does not count it.
    pub running_or_waiting: Option<f64>,
}

impl LoadReading {
    pub fn load(&self) -> ComputerLoad {
        let low = LOW_MEMORY.min(self.memory_total / 100 * LOW_MEMORY_PERCENT);
        let is_queueing = self
            .running_or_waiting
            .is_none_or(|work| work >= self.cores as f64 * WAITING_PER_CORE);
        ComputerLoad {
            is_low_on_memory: self.memory_free < low,
            is_overloaded: self.cpu_percent >= BUSY_PERCENT && is_queueing,
        }
    }
}

/// Reports a load once two readings in a row agree on it, so that a short peak says nothing.
#[derive(Default)]
pub struct SteadyLoad {
    last: ComputerLoad,
    steady: ComputerLoad,
}

impl SteadyLoad {
    pub fn after(&mut self, reading: LoadReading) -> ComputerLoad {
        let load = reading.load();
        if std::mem::replace(&mut self.last, load) == load {
            self.steady = load;
        }
        self.steady
    }
}

pub struct LoadMeter(System);

impl Default for LoadMeter {
    fn default() -> Self {
        let mut system = System::new_with_specifics(RefreshKind::nothing());
        system.refresh_cpu_usage();
        Self(system)
    }
}

impl LoadMeter {
    /// The processor share covers the time since the last reading.
    pub fn read(&mut self) -> LoadReading {
        self.0
            .refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        self.0.refresh_cpu_usage();
        LoadReading {
            memory_total: self.0.total_memory(),
            memory_free: self.0.available_memory(),
            cpu_percent: self.0.global_cpu_usage(),
            cores: self.0.cpus().len(),
            running_or_waiting: cfg!(unix).then(|| System::load_average().one),
        }
    }
}
