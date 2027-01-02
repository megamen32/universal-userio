use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::BTreeMap;
use userio_max_adapter::{
    bound_catalog::{
        read_bound_catalog, BoundCatalogError, ExistingCatalogScope, ExistingMaxCatalogClient,
        FixedCatalogRead, MaxBoundCatalog, ResolvedCatalog,
    },
    ReadError,
};

struct Fake {
    scope: Option<ExistingCatalogScope>,
    rebound: Option<ExistingCatalogScope>,
    checks: Cell<usize>,
    result: Result<ResolvedCatalog, &'static str>,
    calls: Vec<FixedCatalogRead>,
}
impl ExistingMaxCatalogClient for Fake {
    type Error = &'static str;
    fn admitted_catalog_scope(&self) -> Option<&ExistingCatalogScope> {
        let checks = self.checks.get();
        self.checks.set(checks + 1);
        if checks > 0 && self.rebound.is_some() {
            self.rebound.as_ref()
        } else {
            self.scope.as_ref()
        }
    }
    fn ordinary_catalog(
        &mut self,
        request: &FixedCatalogRead,
    ) -> Result<ResolvedCatalog, Self::Error> {
        self.calls.push(request.clone());
        self.result.clone()
    }
}
fn fixture(result: Result<ResolvedCatalog, &'static str>) -> Fake {
    Fake {
        scope: Some(ExistingCatalogScope {
            account_ref: "fixture-account".into(),
        }),
        rebound: None,
        checks: Cell::new(0),
        result,
        calls: vec![],
    }
}
fn catalog() -> ResolvedCatalog {
    ResolvedCatalog {
        rows: vec![
            json!({"id":0,"title":"numeric zero skipped"}),
            json!({"id":"0","newMessages":-1}),
            json!({"id":"7","type":"GROUP_CHAT","newMessages":"2"}),
            json!({"id":"8","title":"fallback","type":"channel_public"}),
            json!({"id":"7","type":"CHAT","newMessages":3}),
        ],
        titles: BTreeMap::from([
            ("0".into(), "Избранное".into()),
            ("7".into(), "resolved".into()),
            ("8".into(), String::new()),
        ]),
    }
}

#[test]
fn one_fixed_account_catalog_read_preserves_order_duplicates_and_actual_projection() {
    let mut fake = fixture(Ok(catalog()));
    let got = read_bound_catalog(Some(&mut fake)).unwrap();
    assert_eq!(fake.calls.len(), 1);
    assert_eq!((fake.calls[0].count(), fake.calls[0].marker()), (50, None));
    assert_eq!(
        got,
        vec![
            json!({"id":"0","title":"Избранное","username":null,"kind":"dm","unread_count":0}),
            json!({"id":"7","title":"resolved","username":null,"kind":"group","unread_count":2}),
            json!({"id":"8","title":"fallback","username":null,"kind":"channel","unread_count":0}),
            json!({"id":"7","title":"resolved","username":null,"kind":"group","unread_count":3}),
        ]
    );
}

#[test]
fn empty_and_projection_malformed_or_transport_error_do_not_retry() {
    let mut f = fixture(Ok(ResolvedCatalog {
        rows: vec![],
        titles: BTreeMap::new(),
    }));
    assert!(read_bound_catalog(Some(&mut f)).unwrap().is_empty());
    assert_eq!(f.calls.len(), 1);
    let mut f = fixture(Err("fixture offline"));
    assert_eq!(
        read_bound_catalog(Some(&mut f)),
        Err(ReadError::Transport(BoundCatalogError::Transport(
            "fixture offline"
        )))
    );
    assert_eq!(f.calls.len(), 1);
    for (row, field) in [
        (Value::Null, "row"),
        (json!({"id":"1","newMessages":"invalid"}), "newMessages"),
    ] {
        let mut f = fixture(Ok(ResolvedCatalog {
            rows: vec![json!({"id":"first"}), row],
            titles: BTreeMap::new(),
        }));
        assert_eq!(
            read_bound_catalog(Some(&mut f)),
            Err(ReadError::InvalidField(field))
        );
        assert_eq!(f.calls.len(), 1);
    }
}

#[test]
fn missing_explicit_catalog_scope_and_rebound_account_make_zero_effects() {
    let mut f = fixture(Ok(catalog()));
    f.scope = None;
    assert_eq!(
        read_bound_catalog::<Fake>(None),
        Err(ReadError::Transport(BoundCatalogError::Unbound))
    );
    assert_eq!(
        read_bound_catalog(Some(&mut f)),
        Err(ReadError::Transport(BoundCatalogError::Unbound))
    );
    assert!(f.calls.is_empty());
    let mut f = fixture(Ok(catalog()));
    f.rebound = Some(ExistingCatalogScope {
        account_ref: "other-fixture-account".into(),
    });
    assert_eq!(
        read_bound_catalog(Some(&mut f)),
        Err(ReadError::Transport(BoundCatalogError::ScopeMismatch))
    );
    assert!(f.calls.is_empty());
    let mut f = fixture(Ok(catalog()));
    f.scope = Some(ExistingCatalogScope {
        account_ref: String::new(),
    });
    assert!(MaxBoundCatalog::from_existing(Some(&mut f)).is_none());
    assert!(f.calls.is_empty());
}
