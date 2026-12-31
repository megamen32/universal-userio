use super::*;
use std::time::Duration;

#[test]
fn exact_legacy_summary_maintenance_trace() {
    let mut schedule = None;
    for line in include_str!("../tests/fixtures/summary_maintenance_schedule.txt").lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let ms = |value: &str| Duration::from_millis(value.parse().unwrap());
        if let ["case", interval, started] = fields.as_slice() {
            schedule = Some(SummaryMaintenanceSchedule::new(ms(interval), ms(started)).unwrap());
        } else if let [now, expected] = fields.as_slice() {
            // A failed callback also consumes the due observation, exactly as
            // legacy _next_run changes before invoking the callback.
            let due = schedule.as_mut().unwrap().take_due(ms(now)).unwrap();
            assert_eq!(due, *expected != "skip", "{line}");
        } else {
            panic!("invalid reference row: {line}");
        }
    }
}

#[test]
fn refuses_invalid_interval_and_overflow_without_consuming_the_deadline() {
    let start = Duration::ZERO;
    assert!(SummaryMaintenanceSchedule::new(Duration::from_secs(59), start).is_err());
    assert!(SummaryMaintenanceSchedule::new(Duration::from_secs(86401), start).is_err());
    assert!(SummaryMaintenanceSchedule::new(Duration::from_secs(60), Duration::MAX).is_err());
    let mut schedule = SummaryMaintenanceSchedule::new(Duration::from_secs(60), start).unwrap();
    assert!(schedule.take_due(Duration::MAX).is_err());
    assert!(schedule.take_due(Duration::from_secs(60)).unwrap());
    assert!(!schedule.take_due(Duration::from_secs(60)).unwrap());
}
