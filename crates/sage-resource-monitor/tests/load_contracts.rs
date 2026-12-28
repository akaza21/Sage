use sage_resource_monitor::{ComputerLoad, LoadReading, SteadyLoad};

const GIB: u64 = 1024 * 1024 * 1024;
const CALM: LoadReading = LoadReading {
    memory_total: 16 * GIB,
    memory_free: 8 * GIB,
    cpu_percent: 20.0,
    cores: 8,
    running_or_waiting: Some(2.0),
};

#[test]
fn a_busy_computer_is_overloaded_only_when_work_waits() {
    let low = |memory_total, memory_free| LoadReading {
        memory_total,
        memory_free,
        ..CALM
    };
    assert!(low(16 * GIB, GIB / 2).load().is_low_on_memory);
    assert!(!low(16 * GIB, GIB).load().is_low_on_memory);
    assert!(!low(512 * GIB, 6 * GIB).load().is_low_on_memory);

    let busy = |running_or_waiting| LoadReading {
        cpu_percent: 99.0,
        running_or_waiting,
        ..CALM
    };
    assert!(!busy(Some(8.0)).load().is_overloaded);
    assert!(busy(Some(16.0)).load().is_overloaded);
    assert!(busy(None).load().is_overloaded);
}

#[test]
fn a_short_peak_says_nothing() {
    let peak = LoadReading {
        memory_free: 0,
        ..CALM
    };
    let mut steady = SteadyLoad::default();
    let calm = ComputerLoad::default();
    assert_eq!(steady.after(peak), calm);
    assert_eq!(steady.after(CALM), calm);
    assert_eq!(steady.after(peak), calm);
    assert!(steady.after(peak).is_low_on_memory);
    assert!(steady.after(CALM).is_low_on_memory);
    assert_eq!(steady.after(CALM), calm);
}
