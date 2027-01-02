use userio_max_adapter::max_web_socket::{MaxWebConnector, SelectedRoute};
const CA: &[u8] =
    include_bytes!("../../userio-provider-http/tests/fixtures/semantic_fictional_ca.pem");
#[test]
fn explicit_certificate_only_ca_constructs_real_selected_connector() {
    assert!(MaxWebConnector::from_selected_ca_pem(SelectedRoute::Direct, CA).is_ok());
    let mut broken = CA.to_vec();
    broken.extend_from_slice(b"\n-----BEGIN PRIVATE KEY-----\nAA==\n-----END PRIVATE KEY-----\n");
    for invalid in [
        b"".as_slice(),
        b"not pem\n",
        b"-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n",
        &broken,
    ] {
        assert!(MaxWebConnector::from_selected_ca_pem(SelectedRoute::Direct, invalid).is_err());
    }
}
