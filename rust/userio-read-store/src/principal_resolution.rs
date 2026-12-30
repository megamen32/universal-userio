//! Private ordering of already verified stage results, without credential
//! parsing, owner lookup, admission, or HTTP/runtime binding.
//! Stage implementations must be trusted adapters; this is not a verifier.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrincipalOrigin {
    ConfiguredService,
    StoredBearer,
    WebSession,
    AnonymousVisitor,
    TrustedProxy,
}

/// An actual adapter's result: None is the legacy verifier's ordinary
/// no-match, not a verifier outage. Errors must not become fallthrough.
pub(crate) type StageResult<P, E> = Result<Option<P>, E>;

/// Lazily invoked internal verifier adapters. No stage is invoked after
/// success or error; in particular anonymous visitor creation (an effect in
/// the legacy implementation) must not be evaluated eagerly.
pub(crate) trait VerifiedPrincipalStages {
    type Principal;
    type Error;
    fn configured_service(&mut self) -> StageResult<Self::Principal, Self::Error>;
    fn stored_bearer(&mut self) -> StageResult<Self::Principal, Self::Error>;
    fn web_session(&mut self) -> StageResult<Self::Principal, Self::Error>;
    fn anonymous_visitor(&mut self) -> StageResult<Self::Principal, Self::Error>;
    fn trusted_proxy(&mut self) -> StageResult<Self::Principal, Self::Error>;
}

/// Retain the exact result's origin and all original restriction facts.
/// The value has no public constructor and grants no resource access.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ResolvedPrincipal<P> {
    origin: PrincipalOrigin,
    principal: P,
}

impl<P> ResolvedPrincipal<P> {
    pub(crate) fn origin(&self) -> PrincipalOrigin {
        self.origin
    }

    pub(crate) fn principal(&self) -> &P {
        &self.principal
    }
}

/// Internal route policy determines proxy eligibility; never take this
/// argument from client headers or query. No policy gate is implemented here.
pub(crate) fn resolve<S: VerifiedPrincipalStages>(
    stages: &mut S,
    route_allows_proxy: bool,
) -> Result<Option<ResolvedPrincipal<S::Principal>>, S::Error> {
    macro_rules! stage {
        ($method:ident, $origin:ident) => {
            if let Some(principal) = stages.$method()? {
                return Ok(Some(ResolvedPrincipal {
                    origin: PrincipalOrigin::$origin,
                    principal,
                }));
            }
        };
    }
    stage!(configured_service, ConfiguredService);
    stage!(stored_bearer, StoredBearer);
    stage!(web_session, WebSession);
    stage!(anonymous_visitor, AnonymousVisitor);
    if route_allows_proxy {
        stage!(trusted_proxy, TrustedProxy);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const ORDER: [PrincipalOrigin; 5] = [
        PrincipalOrigin::ConfiguredService,
        PrincipalOrigin::StoredBearer,
        PrincipalOrigin::WebSession,
        PrincipalOrigin::AnonymousVisitor,
        PrincipalOrigin::TrustedProxy,
    ];

    #[derive(Debug, Eq, PartialEq)]
    struct FictionalFacts {
        id: &'static str,
        restricted: bool,
    }

    type FixtureResult = StageResult<FictionalFacts, &'static str>;
    struct Fixture {
        results: VecDeque<FixtureResult>,
        seen: Vec<PrincipalOrigin>,
    }

    impl Fixture {
        fn next(&mut self, stage: PrincipalOrigin) -> FixtureResult {
            self.seen.push(stage);
            self.results.pop_front().expect("unexpected stage")
        }
    }

    impl VerifiedPrincipalStages for Fixture {
        type Principal = FictionalFacts;
        type Error = &'static str;
        fn configured_service(&mut self) -> FixtureResult {
            self.next(PrincipalOrigin::ConfiguredService)
        }
        fn stored_bearer(&mut self) -> FixtureResult {
            self.next(PrincipalOrigin::StoredBearer)
        }
        fn web_session(&mut self) -> FixtureResult {
            self.next(PrincipalOrigin::WebSession)
        }
        fn anonymous_visitor(&mut self) -> FixtureResult {
            self.next(PrincipalOrigin::AnonymousVisitor)
        }
        fn trusted_proxy(&mut self) -> FixtureResult {
            self.next(PrincipalOrigin::TrustedProxy)
        }
    }

    #[test]
    fn exact_order_short_circuits_each_success_and_preserves_facts() {
        for (i, origin) in ORDER.iter().enumerate() {
            let mut f = Fixture {
                results: (0..i).map(|_| Ok(None)).collect(),
                seen: vec![],
            };
            f.results.push_back(Ok(Some(FictionalFacts {
                id: "fixture",
                restricted: true,
            })));
            let result = resolve(&mut f, true).unwrap().unwrap();
            assert_eq!(result.origin(), *origin);
            assert_eq!(
                result.principal(),
                &FictionalFacts {
                    id: "fixture",
                    restricted: true,
                }
            );
            assert_eq!(f.seen.as_slice(), &ORDER[..=i]);
        }
    }

    #[test]
    fn every_error_stops_without_a_lower_precedence_result() {
        for i in 0..ORDER.len() {
            let mut f = Fixture {
                results: (0..i).map(|_| Ok(None)).collect(),
                seen: vec![],
            };
            f.results.push_back(Err("fixture unavailable"));
            assert_eq!(resolve(&mut f, true), Err("fixture unavailable"));
            assert_eq!(f.seen.as_slice(), &ORDER[..=i]);
        }
    }

    #[test]
    fn no_match_has_no_default_and_proxy_requires_eligible_route() {
        for allowed in [false, true] {
            let count = if allowed { 5 } else { 4 };
            let mut f = Fixture {
                results: (0..count).map(|_| Ok(None)).collect(),
                seen: vec![],
            };
            assert_eq!(resolve(&mut f, allowed), Ok(None));
            assert_eq!(f.seen.as_slice(), &ORDER[..count]);
        }
    }
}
