//! Pure projection of an independently verified legacy web-session join.
//! No cookie parser, token digest, row query, session creation, auth fallback,
//! or owner admission. A maintained compatible cookie parser and a verified
//! same-store session lookup must still be supplied before this can be used.
//! There is intentionally no production constructor for a successful match.

/// Current joined user row from an independently checked session lookup.
/// Neither a supplied user id nor a caller assertion can construct this fact.
pub(crate) struct VerifiedWebSessionMatch<'a> {
    user_id: &'a str,
    username: &'a str,
    current_role: &'a str,
    expires_at: f64,
    source_token_id: Option<&'a str>,
}

pub(crate) enum WebSessionObservation<'a> {
    Unavailable,
    NoMatch,
    Verified(VerifiedWebSessionMatch<'a>),
}

/// Private diagnostic projection only, never an AdmittedOwner or capability.
#[derive(PartialEq, Eq)]
pub(crate) struct ProjectedWebSessionPrincipal<'a> {
    user_id: &'a str,
    username: &'a str,
    role: &'a str,
}

impl<'a> ProjectedWebSessionPrincipal<'a> {
    pub(crate) fn user_id(&self) -> &'a str {
        self.user_id
    }

    pub(crate) fn username(&self) -> &'a str {
        self.username
    }

    pub(crate) fn role(&self) -> &'a str {
        self.role
    }

    pub(crate) fn service_account(&self) -> bool {
        false
    }

    pub(crate) fn read_only(&self) -> bool {
        false
    }
}

pub(crate) enum WebSessionProjection<'a> {
    Unavailable,
    NoMatch,
    Matched(ProjectedWebSessionPrincipal<'a>),
}

/// Preserve the strict expiry boundary of the existing SQL selection.
/// NoMatch includes a missing/removed session or a missing joined user.
/// Invalid clock/expiry metadata is an explicit refusal, not a match.
/// The eventual verified lookup must compare expiry at its own observed
/// time on the same connection. No authorization is inferred from this DTO.
pub(crate) fn project_web_session(
    observation: WebSessionObservation<'_>,
    observed_at: f64,
) -> WebSessionProjection<'_> {
    use WebSessionObservation::*;
    if !observed_at.is_finite() {
        return WebSessionProjection::Unavailable;
    }
    let row = match observation {
        Unavailable => return WebSessionProjection::Unavailable,
        NoMatch => return WebSessionProjection::NoMatch,
        Verified(row) => row,
    };
    // A linked session requires the originating credential and live family policy.
    // This candidate cannot resolve that policy; error, not fallback or owner.
    if row.source_token_id.is_some() || !row.expires_at.is_finite() {
        return WebSessionProjection::Unavailable;
    }
    if row.expires_at <= observed_at {
        return WebSessionProjection::NoMatch;
    }
    WebSessionProjection::Matched(ProjectedWebSessionPrincipal {
        user_id: row.user_id,
        username: row.username,
        role: row.current_role,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fictional_join(role: &str, expires_at: f64) -> WebSessionObservation<'_> {
        WebSessionObservation::Verified(VerifiedWebSessionMatch {
            user_id: "fictional-user",
            username: "Synthetic Display",
            current_role: role,
            expires_at,
            source_token_id: None,
        })
    }

    #[test]
    fn exact_current_row_and_strict_expiry_without_owner_admission() {
        for role in ["owner", "user", "unrecognized"] {
            let WebSessionProjection::Matched(principal) =
                project_web_session(fictional_join(role, 20.25), 20.0)
            else {
                panic!("verified fictional match");
            };
            assert_eq!(principal.user_id(), "fictional-user");
            assert_eq!(principal.username(), "Synthetic Display");
            assert_eq!(principal.role(), role);
            assert!(!principal.service_account());
            assert!(!principal.read_only());
        }
        for expiry in [19.9, 20.0] {
            assert!(matches!(
                project_web_session(fictional_join("owner", expiry), 20.0),
                WebSessionProjection::NoMatch
            ));
        }
    }

    #[test]
    fn missing_removed_and_unavailable_never_project_a_principal() {
        assert!(matches!(
            project_web_session(WebSessionObservation::NoMatch, 20.0),
            WebSessionProjection::NoMatch
        ));
        assert!(matches!(
            project_web_session(WebSessionObservation::Unavailable, 20.0),
            WebSessionProjection::Unavailable
        ));
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(
                project_web_session(fictional_join("owner", 21.0), invalid),
                WebSessionProjection::Unavailable
            ));
            assert!(matches!(
                project_web_session(fictional_join("owner", invalid), 20.0),
                WebSessionProjection::Unavailable
            ));
        }
    }
}

// The child alone may construct a verified match after a fictional SQL join.
// No production constructor or arbitrary connection is introduced.
#[cfg(test)]
#[path = "web_session_stage_fixture.rs"]
mod stage_fixture;
