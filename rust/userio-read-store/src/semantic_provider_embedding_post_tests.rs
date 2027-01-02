    use super::super::super::super::super::super::super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::super::super::super::super::super::super::tests::{
        register, retained, HEADERS, OWNER,
    };
    use super::super::super::super::super::super::tests::setup_with_token_columns;
    use super::super::super::super::super::tests::selected;
    use super::*;
    use std::{ffi::OsString, io::Cursor};

    fn tokens(name: &str) -> Option<OsString> {
        match name {
            "USERIO_SEARCH_QDRANT_TOKEN" => Some("fictional-q-token".into()),
            "USERIO_SEARCH_EMBEDDING_TOKEN" => Some("fictional-embedding-token".into()),
            _ => panic!("unrecognized fictional selector"),
        }
    }

    struct FakeRunner {
        calls: usize,
        response_model: &'static str,
        status: u16,
    }
    impl EmbeddingPostRunner for FakeRunner {
        fn post(
            &mut self,
            input: &PrivateEmbeddingPostInput<'_>,
        ) -> Result<UntrustedSemanticHttpEnvelope, EmbeddingPostError> {
            self.calls += 1;
            assert_eq!(
                input.target,
                "https://embedding.fixture.invalid/v1/embeddings"
            );
            assert!(input.endpoint.confirms_embedding_target(&input.target));
            assert!(input.token == "fictional-embedding-token");
            let body: serde_json::Value = serde_json::from_slice(&input.body).unwrap();
            assert_eq!(
                body,
                serde_json::json!({"model":"fictional-model","input":["First Fixture"]})
            );
            let mut vector = vec![0.0; 1024];
            vector[0] = 3.0;
            vector[1] = 4.0;
            let response=serde_json::to_vec(&serde_json::json!({"model":self.response_model,"data":[{"index":0,"embedding":vector}]})).unwrap();
            decode_semantic_http_response(input.endpoint, self.status, Cursor::new(response))
                .map_err(EmbeddingPostError::Http)
        }
    }

    #[test]
    fn actual_orchestrator_refuses_unsupported_request_and_foreign_runtime_before_effects() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "orchestration-refusal.sqlite");
        let other_path = configured_fixture(&fixture, "orchestration-other.sqlite");
        setup_with_token_columns(&db_path);
        setup_with_token_columns(&other_path);
        let runtime = retained(&db_path);
        let other = retained(&other_path);
        // No selected semantic configuration or provider agent exists.
        for route in [
            "/v1/search?q=fixture&scope=message&mode=semantic",
            "/v1/search?q=fixture&scope=message&mode=hybrid&match_type=fuzzy",
        ] {
            let bound = runtime
                .verify_private_retained_semantic_message("GET", route, &HEADERS)
                .unwrap();
            let refused = runtime
                .execute_private_retained_semantic_response(&bound)
                .err()
                .unwrap();
            assert_eq!(refused.status, 503);
        }
        let bound = runtime
            .verify_private_retained_semantic_message(
                "GET",
                "/v1/search?q=fixture&scope=message&mode=semantic&match_type=exact",
                &HEADERS,
            )
            .unwrap();
        assert!(other
            .execute_private_retained_semantic_response(&bound)
            .is_err());
    }

    #[test]
    fn exact_retained_fixed_post_same_request_receipt_and_no_replay_fake_runner_only() {
        let fixture = Fixture::new();
        let db_path = configured_fixture(&fixture, "private-embedding-post.sqlite");
        setup_with_token_columns(&db_path);
        let direct = selected("https://qdrant.fixture.invalid", false, None, "17");
        register(&db_path, OWNER, &direct.embedding.query);
        let runtime = retained(&db_path);
        let route="/v1/search?q=%20First%20Fixture%20&scope=message&mode=semantic&q=ignored&model=fictional-other";
        let bound = runtime
            .verify_private_retained_semantic_message("GET", route, &HEADERS)
            .unwrap();
        let query = runtime
            .prepare_with_selected_semantic_defaults(&bound, &direct.embedding.query)
            .unwrap();
        let embedding = query
            .observe_with_selected_embedding_defaults(&direct.embedding)
            .unwrap();
        let credentials = embedding
            .select_with_held_defaults(&direct.embedding, tokens)
            .unwrap();
        let spec = credentials
            .select_with_held_client_defaults(&direct, tokens)
            .unwrap();
        let tls = spec.select_with_held_tls_defaults(&direct, tokens).unwrap();
        let agents = tls
            .fictional_agents_with_held_defaults(&direct, tokens)
            .unwrap();
        let shape = shape_from_actual_retained_query(&tls).unwrap();
        let request = BoundEmbeddingRequestShape {
            agents: &agents,
            shape,
            attempted: std::cell::Cell::new(false),
        };
        let check = || {
            tls.recheck_with_held_tls_defaults(&direct, tokens)
                .map_err(|_| EmbeddingPostError::Unavailable)?;
            let shape =
                shape_from_actual_retained_query(&tls).map_err(EmbeddingPostError::Proof)?;
            if shape != request.shape {
                return Err(EmbeddingPostError::Changed);
            }
            Ok(())
        };
        let mut runner = FakeRunner {
            calls: 0,
            response_model: "fictional-http",
            status: 200,
        };
        let receipt = request.execute_with_runner(&mut runner, check).unwrap();
        assert_eq!(runner.calls, 1);
        assert!(std::ptr::eq(receipt.request, &request));
        assert_eq!(receipt.status, 200);
        assert_eq!(receipt.vector.len(), 1024);
        assert!((receipt.vector[0] - 0.6).abs() < 1e-12 && (receipt.vector[1] - 0.8).abs() < 1e-12);
        assert_eq!(
            request
                .execute_with_runner(&mut runner, || panic!("one attempt only"))
                .err(),
            Some(EmbeddingPostError::AlreadyAttempted)
        );
        assert_eq!(runner.calls, 1);
        // No real agent exists in this synthetic pair even if the production
        // method is mistakenly selected by a test caller.
        assert_eq!(
            request.execute_private_embedding_post().err(),
            Some(EmbeddingPostError::Unavailable)
        );

        let make_request = || BoundEmbeddingRequestShape {
            agents: &agents,
            shape: shape_from_actual_retained_query(&tls).unwrap(),
            attempted: std::cell::Cell::new(false),
        };
        let wrong = make_request();
        let mut wrong_runner = FakeRunner {
            calls: 0,
            response_model: "fictional-wrong-pin",
            status: 200,
        };
        assert_eq!(
            wrong
                .execute_with_runner(&mut wrong_runner, || {
                    tls.recheck_with_held_tls_defaults(&direct, tokens)
                        .map_err(|_| EmbeddingPostError::Unavailable)
                })
                .err(),
            Some(EmbeddingPostError::Response(
                EmbeddingResponseError::IdentityMismatch
            ))
        );
        assert_eq!(wrong_runner.calls, 1);
        assert_eq!(
            wrong
                .execute_with_runner(&mut wrong_runner, || panic!("no retry on invalid response"))
                .err(),
            Some(EmbeddingPostError::AlreadyAttempted)
        );

        let stale = make_request();
        let mut stale_runner = FakeRunner {
            calls: 0,
            response_model: "fictional-http",
            status: 200,
        };
        let mut checks = 0;
        assert_eq!(
            stale
                .execute_with_runner(&mut stale_runner, || {
                    checks += 1;
                    if checks == 3 {
                        return Err(EmbeddingPostError::Changed);
                    }
                    tls.recheck_with_held_tls_defaults(&direct, tokens)
                        .map_err(|_| EmbeddingPostError::Unavailable)
                })
                .err(),
            Some(EmbeddingPostError::Changed)
        );
        assert_eq!(stale_runner.calls, 1);
        assert_eq!(
            stale
                .execute_with_runner(&mut stale_runner, || panic!("no retry after effect"))
                .err(),
            Some(EmbeddingPostError::AlreadyAttempted)
        );
    }
