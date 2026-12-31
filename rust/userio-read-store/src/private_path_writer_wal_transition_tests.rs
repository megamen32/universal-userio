use super::super::super::super::PathIdentity;
use super::*;

fn fixture_inode(inode: u64) -> MountPathIdentity {
    MountPathIdentity {
        path: PathIdentity {
            device: 1,
            inode,
            mode: libc::S_IFREG as u32 | 0o600,
            uid: 123,
            gid: 456,
        },
        mount_id: 9,
        filesystem: libc::EXT4_SUPER_MAGIC as i64,
    }
}
fn header() -> [u8; 100] {
    let mut before = [0u8; 100];
    before[..16].copy_from_slice(b"SQLite format 3\0");
    before[18..20].copy_from_slice(&[1, 1]);
    before[24..28].copy_from_slice(&4u32.to_be_bytes());
    before[92..96].copy_from_slice(&4u32.to_be_bytes());
    before
}
#[test]
fn exact_pinned_header_delta_and_wrap() {
    let mut before = header();
    let expected = ExpectedWalHeader::from_rollback(&before).0;
    assert_eq!(expected[18..20], [2, 2]);
    assert_eq!(&expected[24..28], &5u32.to_be_bytes());
    assert_eq!(&expected[92..96], &5u32.to_be_bytes());
    assert_eq!(&expected[96..100], &AUDITED_SQLITE_VERSION.to_be_bytes());
    for i in 0..100 {
        if ![18, 19].contains(&i) && !(24..28).contains(&i) && !(92..100).contains(&i) {
            assert_eq!(before[i], expected[i]);
        }
    }
    before[24..28].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(
        &ExpectedWalHeader::from_rollback(&before).0[24..28],
        &0u32.to_be_bytes()
    );
}

#[test]
fn projected_shapes_never_authorize_retry_or_recovery() {
    let before = header();
    let expected = ExpectedWalHeader::from_rollback(&before);
    let main = PrivatePathFacts {
        chain: vec![fixture_inode(10)],
        file_size: 4096,
        file_links: 1,
    };
    let mut state = ProjectedTransitionState {
        main: &main,
        header: &before,
        journal_present: false,
        wal: None,
        shm: None,
        reported_mode: Some("delete"),
    };
    let classify = |s: &ProjectedTransitionState<'_>| classify_shape(&before, &expected, &main, s);
    assert_eq!(
        classify(&state),
        ProjectedWalOutcome::ProjectedRollbackShapeUnverified
    );
    state.header = &expected.0;
    state.reported_mode = Some("wal");
    assert_eq!(
        classify(&state),
        ProjectedWalOutcome::ProjectedWalShapeUnverified
    );
    let w = fixture_inode(11);
    let s = fixture_inode(12);
    state.wal = Some(ProjectedSidecar {
        metadata: &w,
        links: 1,
        size: 0,
        matching_own_descriptors: 1,
    });
    assert_eq!(
        classify(&state),
        ProjectedWalOutcome::IndeterminateNeverRetry
    );
    state.shm = Some(ProjectedSidecar {
        metadata: &s,
        links: 1,
        size: INITIAL_WAL_INDEX_PAGE,
        matching_own_descriptors: 1,
    });
    assert_eq!(
        classify(&state),
        ProjectedWalOutcome::ProjectedWalShapeUnverified
    );
    state.wal.as_mut().unwrap().size = 32;
    assert_eq!(
        classify(&state),
        ProjectedWalOutcome::IndeterminateNeverRetry
    );
    state.wal.as_mut().unwrap().size = 0;
    state.shm.as_mut().unwrap().metadata = &w;
    assert_eq!(
        classify(&state),
        ProjectedWalOutcome::IndeterminateNeverRetry
    );
    state.journal_present = true;
    assert_eq!(
        classify(&state),
        ProjectedWalOutcome::IndeterminateNeverRetry
    );
}
