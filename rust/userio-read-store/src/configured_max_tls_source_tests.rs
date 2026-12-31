use super::*;
fn get<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl FnMut(&str) -> Option<OsString> + 'a {
    move |key| {
        pairs
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| OsString::from(v))
    }
}
#[test]
fn direct_requires_existing_explicit_ca_and_no_implicit_proxy() {
    assert!(select_policy(&Route::Direct, get(&[])).is_err());
    let policy = select_policy(
        &Route::Direct,
        get(&[("WEBSOCKET_CLIENT_CA_BUNDLE", "/etc/ssl/certs/fictional.pem")]),
    )
    .unwrap();
    assert_eq!(policy.ca, PathBuf::from("/etc/ssl/certs/fictional.pem"));
    assert!(policy.empty_dir.is_none());
    for name in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        assert!(select_policy(
            &Route::Direct,
            get(&[
                ("WEBSOCKET_CLIENT_CA_BUNDLE", "/etc/ssl/certs/fictional.pem"),
                (name, "http://fictional.invalid:100")
            ])
        )
        .is_err());
    }
    for path in [
        "relative.pem",
        "/etc/ssl/../fictional.pem",
        "/etc//ssl/fictional.pem",
        "/",
    ] {
        assert!(
            select_policy(&Route::Direct, get(&[("WEBSOCKET_CLIENT_CA_BUNDLE", path)])).is_err()
        );
    }
}
#[test]
fn socks_needs_explicit_system_file_and_empty_directory_not_websocket_override() {
    let route = Route::Socks5 {
        host: "fixture.invalid".into(),
        port: 1080,
    };
    assert!(select_policy(
        &route,
        get(&[("WEBSOCKET_CLIENT_CA_BUNDLE", "/etc/ssl/certs/fictional.pem")])
    )
    .is_err());
    assert!(select_policy(
        &route,
        get(&[("SSL_CERT_FILE", "/etc/ssl/certs/fictional.pem")])
    )
    .is_err());
    let policy = select_policy(
        &route,
        get(&[
            ("SSL_CERT_FILE", "/etc/ssl/certs/fictional.pem"),
            ("SSL_CERT_DIR", "/etc/ssl/empty-fixture"),
        ]),
    )
    .unwrap();
    assert_eq!(policy.ca, PathBuf::from("/etc/ssl/certs/fictional.pem"));
    assert_eq!(
        policy.empty_dir,
        Some(PathBuf::from("/etc/ssl/empty-fixture"))
    );
    assert!(select_policy(
        &route,
        get(&[
            ("SSL_CERT_FILE", "/etc/ssl/certs/fictional.pem"),
            ("SSL_CERT_DIR", "/etc/ssl/one:/etc/ssl/two")
        ])
    )
    .is_err());
}
