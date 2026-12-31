use super::*;

#[test]
fn actual_legacy_check_schedule() {
    for line in include_str!("../tests/fixtures/delivery_reconciliation_schedule.tsv")
        .lines()
        .skip(1)
    {
        let values: Vec<_> = line.split_whitespace().collect();
        let attempts = values[0].parse().unwrap();
        let observed_at = values[1].parse().unwrap();
        let next: f64 = values[2].parse().unwrap();
        let terminal: bool = values[3].parse().unwrap();
        let got = plan_automatic_telegram_check(attempts, observed_at).unwrap();
        assert_eq!(got.next_check_at, next, "{line}");
        assert_eq!(got.terminal_unknown, terminal, "{line}");
    }
}

#[test]
fn refuses_invalid_stored_attempts_or_unusable_clock() {
    for (attempts, now) in [
        (-1, 1000.0),
        (i64::MAX, 1000.0),
        (0, -1.0),
        (0, f64::NAN),
        (0, f64::INFINITY),
        (0, f64::MAX),
    ] {
        assert!(plan_automatic_telegram_check(attempts, now).is_err());
    }
}

#[test]
fn sixth_unknown_is_not_the_end_of_the_existing_record_transition() {
    let mut row = DraftState {
        status: DraftStatus::Sending,
        delivery_state: "claimed".into(),
        generation: 1,
        receipt: String::new(),
        metadata: CheckMetadata {
            attempts: 5,
            next_check_at: None,
            last_checked_at: None,
            reason: String::new(),
            evidence_json: "{}".into(),
        },
    };
    for (now, expected_attempts) in [(1000.0, 6), (8200.0, 7)] {
        let schedule = plan_automatic_telegram_check(row.metadata.attempts, now).unwrap();
        let check = Check {
            now,
            automatic: true,
            terminal_unknown: schedule.terminal_unknown,
            next_check_at: Some(schedule.next_check_at),
            previous_status: None,
            previous_delivery_state: None,
            expected_generation: Some(1),
            expected_lease_owner: Some("fictional-worker"),
            resolution: Some("unknown"),
            receipt: None,
            reason: None,
            evidence_json: "{}",
        };
        let transition = reconcile_record(
            &row,
            Some(Lease {
                worker_id: "fictional-worker",
                lease_until: now + 120.0,
            }),
            &check,
        )
        .unwrap();
        assert!(transition.stale.is_none());
        row = transition.final_state;
        assert_eq!(row.status, DraftStatus::DeliveryUnknown);
        assert_eq!(row.metadata.attempts, expected_attempts);
        assert_eq!(row.metadata.next_check_at, Some(now + 7200.0));
    }
}
