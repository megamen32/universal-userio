//! One private timer policy shared with the selected native process startup.
#[path = "../../userio-core/src/summary_maintenance_schedule.rs"]
mod shared;
pub(crate) use shared::{SummaryMaintenanceSchedule, SummaryScheduleError};

#[cfg(test)]
#[path = "summary_maintenance_schedule_tests.rs"]
mod tests;
