pub mod layout_store;
pub mod multi_monitor;
#[cfg(target_os = "android")]
pub mod single_monitor;

pub use layout_store::{HostLayoutStore, SavedHostRecord};
#[cfg(target_os = "android")]
pub use multi_monitor::MultiMonitorQuestRuntime;
pub use multi_monitor::{
    resolve_arc_layouts, MonitorStream, MonitorStreamTable, DEFAULT_MAX_VIRTUAL_MONITORS,
};
#[cfg(target_os = "android")]
pub use single_monitor::SingleMonitorQuestRuntime;
