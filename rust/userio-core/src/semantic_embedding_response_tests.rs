use super::*;
use serde_json::json;

fn contract<'a>(
    version: &'a str,
    http: &'a str,
    mesh: &'a str,
    dimensions: usize,
    batch_size: usize,
) -> EmbeddingResponseContract<'a> {
    EmbeddingResponseContract {
        identity_version: version,
        expected_http_model: http,
        expected_mesh_model: mesh,
        dimensions,
        batch_size,
    }
}
fn approx(actual: &[f64], expected: &[f64]) {
    assert_eq!(actual.len(), expected.len());
    for (a, e) in actual.iter().zip(expected) {
        assert!((a - e).abs() <= 1e-12);
    }
}

#[test]
fn separate_selected_transport_identity_pins_and_legacy_unpinned_path() {
    let v1 = contract("v1", "fictional-http-model", "fictional-mesh-model", 2, 1);
    assert_eq!(
        expected_response_model(&v1, EmbeddingTransport::Http),
        Ok(Some("fictional-http-model"))
    );
    assert_eq!(
        expected_response_model(&v1, EmbeddingTransport::Mesh),
        Ok(Some("fictional-mesh-model"))
    );
    let response = json!({"model":"fictional-http-model","data":[{"embedding":[3,4]}]});
    let accepted = normalize_embedding_response(&v1, EmbeddingTransport::Http, &response).unwrap();
    approx(&accepted[0], &[0.6, 0.8]);
    assert_eq!(
        normalize_embedding_response(&v1, EmbeddingTransport::Mesh, &response),
        Err(EmbeddingResponseError::IdentityMismatch)
    );
    assert_eq!(
        expected_response_model(
            &contract("v1", "fictional-http-model", "", 2, 1),
            EmbeddingTransport::Mesh
        ),
        Err(EmbeddingResponseError::MissingIdentityPin)
    );
    assert_eq!(
        expected_response_model(
            &contract(
                "unknown",
                "fictional-http-model",
                "fictional-mesh-model",
                2,
                1
            ),
            EmbeddingTransport::Http
        ),
        Err(EmbeddingResponseError::UnsupportedIdentityVersion)
    );
    let unpinned = contract("", "", "", 2, 1);
    assert_eq!(
        expected_response_model(&unpinned, EmbeddingTransport::Mesh),
        Ok(None)
    );
    let accepted = normalize_embedding_response(
        &unpinned,
        EmbeddingTransport::Mesh,
        &json!({"data":[{"embedding":[3,4]}]}),
    )
    .unwrap();
    approx(&accepted[0], &[0.6, 0.8]);
}

#[test]
fn stable_python_integer_order_including_missing_ties_and_numeric_lexemes() {
    let c = contract("", "", "", 2, 5);
    // Exact legacy order: negative, omitted index 0, numeric float 0,
    // Unicode decimal 1, explicit integer 1 (stable tie).
    let response = json!({"data":[
        {"index":"+٠_١","embedding":[3,4]},
        {"embedding":[0,1]},
        {"index":-1.8,"embedding":[-1,0]},
        {"index":0.9,"embedding":[1,0]},
        {"index":1,"embedding":[4,3]}
    ]});
    let vectors = normalize_embedding_response(&c, EmbeddingTransport::Http, &response).unwrap();
    for (actual, expected) in
        vectors
            .iter()
            .zip([[-1.0, 0.0], [0.0, 1.0], [1.0, 0.0], [0.6, 0.8], [0.8, 0.6]])
    {
        approx(actual, &expected);
    }
    let huge = contract("", "", "", 1, 3);
    let response = json!({"data":[
        {"index":"9999999999999999999999999","embedding":[1]},
        {"index":"-9999999999999999999999999","embedding":[-1]},
        {"index":"0","embedding":[0]}
    ]});
    assert_eq!(
        normalize_embedding_response(&huge, EmbeddingTransport::Http, &response).unwrap(),
        vec![vec![-1.0], vec![0.0], vec![1.0]]
    );
}

#[test]
fn legacy_numeric_filter_bool_and_zero_norm() {
    let c = contract("", "", "", 2, 2);
    let response = json!({"data":[
        {"index":1,"embedding":[-0.0,0]},
        {"index":0,"embedding":["ignored",3,true,null]}
    ]});
    let vectors = normalize_embedding_response(&c, EmbeddingTransport::Http, &response).unwrap();
    approx(&vectors[0], &[3.0 / 10.0_f64.sqrt(), 1.0 / 10.0_f64.sqrt()]);
    assert_eq!(vectors[1], vec![0.0, 0.0]);
    assert!(vectors[1].iter().all(|value| !value.is_sign_negative()));
}

#[test]
fn identity_batch_dimension_and_malformed_refusal_never_returns_partial_vectors() {
    let c = contract("v1", "fixture-model", "fixture-model-mesh", 2, 2);
    for (response, expected) in [
        (
            json!({"model":"foreign","data":[]}),
            EmbeddingResponseError::IdentityMismatch,
        ),
        (
            json!({"model":"fixture-model","data":[{"embedding":[1,2]}]}),
            EmbeddingResponseError::IncompleteBatch,
        ),
        (
            json!({"model":"fixture-model","data":[{"embedding":[1,2]},{"embedding":[1]}]}),
            EmbeddingResponseError::DimensionMismatch,
        ),
        (
            json!({"model":"fixture-model","data":[{"index":null,"embedding":[1,2]},{"embedding":[1,2]}]}),
            EmbeddingResponseError::MalformedResponse,
        ),
        (
            json!({"model":"fixture-model","data":[{"index":"1__0","embedding":[1,2]},{"embedding":[1,2]}]}),
            EmbeddingResponseError::MalformedResponse,
        ),
        (
            json!({"model":"fixture-model","data":[{"index":1e40,"embedding":[1,2]},{"embedding":[1,2]}]}),
            EmbeddingResponseError::MalformedResponse,
        ),
    ] {
        assert_eq!(
            normalize_embedding_response(&c, EmbeddingTransport::Http, &response),
            Err(expected)
        );
    }
    let c = contract("", "", "", 2, 1);
    assert_eq!(
        normalize_embedding_response(&c, EmbeddingTransport::Http, &json!({"data":null})),
        Err(EmbeddingResponseError::IncompleteBatch)
    );
    assert_eq!(
        normalize_embedding_response(
            &c,
            EmbeddingTransport::Http,
            &json!({"data":[{"embedding":[1e308,1]}]})
        ),
        Err(EmbeddingResponseError::InvalidNumeric)
    );
}

#[test]
fn stable_reference_normalization_and_dimension_guard() {
    let c = contract("", "", "", 4, 1);
    let response = json!({"data":[{"embedding":[1e8,1,1,-1e8]}]});
    let vectors = normalize_embedding_response(&c, EmbeddingTransport::Http, &response).unwrap();
    approx(
        &vectors[0],
        &[
            0.7071067811865475,
            7.071067811865475e-9,
            7.071067811865475e-9,
            -0.7071067811865475,
        ],
    );
    assert_eq!(
        normalize_embedding_response(
            &contract("", "", "", 0, 1),
            EmbeddingTransport::Http,
            &json!({"data":[{"embedding":[]}]})
        ),
        Err(EmbeddingResponseError::DimensionMismatch)
    );
}
