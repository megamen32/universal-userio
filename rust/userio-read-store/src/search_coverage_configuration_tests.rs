use super::super::super::tests::{configured_metadata::configured_fixture, Fixture};
use super::*;
use crate::{
    auth_startup_config::fictional_auth_startup,
    read_process_startup::{combined_selection::fictional_pair, select_startup},
};
use rusqlite::Connection;
use std::{fs, path::Path};

const ROUTE: &str = "/v1/search?q=fixture&scope=message&mode=text&match_type=exact";
const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-coverage-config")];

fn defaults(with_suffix: bool) -> SelectedCoverageDefaults {
    select_defaults(|name| match name {
        "USERIO_SEARCH_QDRANT_URL" => Some(" https://fixture-q.invalid ".into()),
        "USERIO_SEARCH_QDRANT_COLLECTION" => Some(" fixture-collection ".into()),
        "USERIO_SEARCH_EMBEDDING_URL" => Some(" https://fixture-e.invalid ".into()),
        "USERIO_SEARCH_EMBEDDING_MODEL" => Some(" fixture-model ".into()),
        "USERIO_SEARCH_EMBEDDING_DIMENSIONS" => Some("1024".into()),
        "USERIO_SEARCH_RESPONSE_IDENTITY_VERSION" if with_suffix => Some(" v1 ".into()),
        "USERIO_SEARCH_EXPECTED_HTTP_MODEL" if with_suffix => Some(" модель \"http\" ".into()),
        "USERIO_SEARCH_EXPECTED_MESH_MODEL" if with_suffix => Some(" mesh-☃ ".into()),
        _ => None,
    })
    .unwrap()
}

fn fingerprint(
    saved: &SavedCoverageFields,
    deployment: &SelectedCoverageDefaults,
) -> Option<String> {
    effective_fingerprint(saved, deployment).unwrap()
}

#[test]
fn actual_legacy_ast_reference_fingerprints_and_dimensions() {
    // Exact golden hashes generated from legacy resolve_settings and
    // config_fingerprint AST on fictional values only.
    let inherited = SavedCoverageFields::default();
    let env = defaults(false);
    assert_eq!(
        fingerprint(&inherited, &env).as_deref(),
        Some("b9617931d8cfcfa2f23875d4a72ffc6a")
    );
    let override_fields = SavedCoverageFields {
        endpoints: [
            "  https://owner-fixture.invalid  ".into(),
            String::new(),
            String::new(),
            " Μοντέλο☃ ".into(),
        ],
        dimensions: "+٠_١_٠٢٤".into(),
    };
    assert_eq!(
        fingerprint(&override_fields, &defaults(true)).as_deref(),
        Some("17b7ddf952180794f992346f40587e60")
    );
    for (raw, expected) in [
        ("not-number", "dea85c073552c8eff011e86b29a7172c"),
        ("0", "dea85c073552c8eff011e86b29a7172c"),
        (
            "999999999999999999999999999999",
            "989e4992a9c8894ae4d1eff219ac3242",
        ),
    ] {
        let saved = SavedCoverageFields {
            dimensions: raw.into(),
            ..Default::default()
        };
        assert_eq!(fingerprint(&saved, &env).as_deref(), Some(expected));
    }
    let missing = select_defaults(|name| {
        if name == "USERIO_SEARCH_QDRANT_COLLECTION" {
            None
        } else {
            DEPLOYMENT_NAMES
                .iter()
                .position(|key| *key == name)
                .map(|i| env.values[i].clone().into())
        }
    })
    .unwrap();
    assert_eq!(fingerprint(&inherited, &missing), None);
    let mut only_models = defaults(false);
    only_models.values[6] = "fixture-model-changed".into();
    assert_eq!(
        fingerprint(&inherited, &only_models),
        fingerprint(&inherited, &env)
    );
}

#[test]
fn selector_uses_only_exact_eight_names_and_invalid_encoding_is_not_absence() {
    let mut names = Vec::new();
    let selected = select_defaults(|name| {
        names.push(name.to_owned());
        None
    })
    .unwrap();
    assert_eq!(names, DEPLOYMENT_NAMES);
    assert_eq!(
        fingerprint(&SavedCoverageFields::default(), &selected),
        None
    );
    use std::os::unix::ffi::OsStringExt;
    assert!(select_defaults(|name| if name == DEPLOYMENT_NAMES[0] {
        Some(OsString::from_vec(vec![0xff]))
    } else {
        None
    })
    .is_err());
}

fn retained(path: &Path, service: &str) -> PrivateCombinedReadRuntime {
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    fictional_pair(read, fictional_auth_startup(service, "").unwrap())
        .unwrap()
        .open_combined_read_runtime()
        .unwrap()
}

fn fixture_settings(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
        CREATE TABLE IF NOT EXISTS user_search_settings (
            user_id TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 0,qdrant_url TEXT NOT NULL DEFAULT '',
            qdrant_collection TEXT NOT NULL DEFAULT '',embedding_url TEXT NOT NULL DEFAULT '',
            embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
        INSERT INTO user_search_settings(user_id,qdrant_url,qdrant_collection,embedding_url,embedding_model,dimensions)
            VALUES('fictional-other-owner','foreign-q','foreign-c','foreign-e','foreign-m',7);").unwrap();
}

#[test]
fn actual_same_retained_owner_configuration_observation_does_not_read_foreign_row() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-config.sqlite");
    fixture_settings(&path);
    let runtime = retained(&path, "fictional-coverage-config");
    let other = retained(&path, "fictional-other-coverage");
    let bound = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let before = fs::read(&path).unwrap();
    let empty = select_defaults(|_| None).unwrap();
    let observed = runtime
        .observe_with_selected_coverage_defaults(&bound, &empty)
        .unwrap();
    assert!(matches!(
        observed.rechecked_configuration().unwrap(),
        CoverageConfiguration::NotConfigured
    ));
    let env = defaults(false);
    let observed = runtime
        .observe_with_selected_coverage_defaults(&bound, &env)
        .unwrap();
    assert!(matches!(
        observed.rechecked_configuration().unwrap(),
        CoverageConfiguration::Configured {
            fingerprint: "b9617931d8cfcfa2f23875d4a72ffc6a"
        }
    ));
    assert_eq!(
        other
            .observe_with_selected_coverage_defaults(&bound, &env)
            .err()
            .unwrap()
            .status,
        403
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn next_request_uses_new_fingerprint_and_disabled_flag_is_not_identity() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-config-change.sqlite");
    fixture_settings(&path);
    let db = Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_search_settings(user_id,enabled,qdrant_url,qdrant_collection,embedding_url,embedding_model,dimensions)
        VALUES('fictional-configured-owner',0,' https://owner-fixture.invalid ','','',' Μοντέλο☃ ',1024)").unwrap();
    drop(db);
    let runtime = retained(&path, "fictional-coverage-config");
    let bound = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let env = defaults(true);
    let observed = runtime
        .observe_with_selected_coverage_defaults(&bound, &env)
        .unwrap();
    assert!(matches!(
        observed.rechecked_configuration().unwrap(),
        CoverageConfiguration::Configured {
            fingerprint: "17b7ddf952180794f992346f40587e60"
        }
    ));
    let db = Connection::open(&path).unwrap();
    db.execute(
        "UPDATE user_search_settings SET enabled=1 WHERE user_id='fictional-configured-owner'",
        [],
    )
    .unwrap();
    drop(db);
    let next = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 11.0)
        .unwrap();
    let observed = runtime
        .observe_with_selected_coverage_defaults(&next, &env)
        .unwrap();
    assert!(matches!(
        observed.rechecked_configuration().unwrap(),
        CoverageConfiguration::Configured {
            fingerprint: "17b7ddf952180794f992346f40587e60"
        }
    ));
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE user_search_settings SET embedding_model='fixture-new-model' WHERE user_id='fictional-configured-owner'",[]).unwrap();
    drop(db);
    let next = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 12.0)
        .unwrap();
    let observed = runtime
        .observe_with_selected_coverage_defaults(&next, &env)
        .unwrap();
    let CoverageConfiguration::Configured { fingerprint } =
        observed.rechecked_configuration().unwrap()
    else {
        panic!("missing fingerprint")
    };
    assert_ne!(fingerprint, "17b7ddf952180794f992346f40587e60");
}

#[test]
fn unavailable_settings_schema_and_stale_admission_are_not_unconfigured() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-config-stale.sqlite");
    fixture_settings(&path);
    let runtime = retained(&path, "fictional-coverage-config");
    let bound = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let env = defaults(false);
    let observed = runtime
        .observe_with_selected_coverage_defaults(&bound, &env)
        .unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:read'",[]).unwrap();
    drop(db);
    assert!(observed.rechecked_configuration().is_err());
    let db = Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        DROP TABLE user_search_settings;").unwrap();
    drop(db);
    let next = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 11.0)
        .unwrap();
    assert_eq!(
        runtime
            .observe_with_selected_coverage_defaults(&next, &env)
            .err()
            .unwrap()
            .status,
        503
    );
}
