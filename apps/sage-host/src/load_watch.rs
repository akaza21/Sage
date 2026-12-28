//! Tells connected computers when this one runs out of memory or processor time.

use std::sync::Arc;
use std::time::Duration;

use sage_host_protocol::event::HostEvent;
use sage_resource_monitor::{ComputerLoad, LoadMeter, SteadyLoad};

use crate::daemon_queue::DaemonState;

const READ_EVERY: Duration = Duration::from_secs(15);

/// Says it again while the computer is loaded, for clients that connected meanwhile.
pub(crate) async fn watch_load(state: Arc<DaemonState>) {
    let mut meter = LoadMeter::default();
    let mut steady = SteadyLoad::default();
    let mut told = ComputerLoad::default();
    loop {
        tokio::time::sleep(READ_EVERY).await;
        if state.connected_client_count() == 0 {
            steady = SteadyLoad::default();
            told = ComputerLoad::default();
            continue;
        }
        let load = steady.after(meter.read());
        if load != told || !load.is_calm() {
            state.engine.emit(HostEvent::ComputerLoad {
                is_low_on_memory: load.is_low_on_memory,
                is_overloaded: load.is_overloaded,
            });
        }
        told = load;
    }
}
