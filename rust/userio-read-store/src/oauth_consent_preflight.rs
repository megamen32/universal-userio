//! Private pure legacy OAuth consent presentation and preflight ordering.
//! No request parser, session verification, credential handling, HTML
//! rendering, code/consent issuance, redirect, storage or public dispatch.
//! Verified input constructors deliberately remain unbound in production.
//! These are already observed values, not an effect orchestration API: a
//! future adapter must preserve the legacy GET/POST handler evaluation order.
//! In particular POST evaluates _form() and _oauth_session() before entering
//! authorize() (request validation then consent); GET validates the request
//! before evaluating the session and login options. Do not reorder effects.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ProtocolError {
    error: &'static str,
    description: &'static str,
    status: u16,
}

const CONSENT_REQUIRED: ProtocolError = ProtocolError {
    error: "access_denied", description: "consent is required", status: 400,
};

/// Values from the existing authorize_request validation only. A raw HTTP
/// form must not construct this value. This contains no authority or user ID.
struct ValidatedRequest<'a> {
    client_id: &'a str,
    redirect_uri: &'a str,
    scope: &'a str,
    state: &'a str,
    code_challenge: Option<&'a str>,
    code_challenge_method: &'a str,
}

enum RequestObservation<'a> {
    Refused(ProtocolError),
    Unavailable,
    Validated(ValidatedRequest<'a>),
}

/// A display name only from an already verified current cabinet/OAuth
/// session. Never convert it into a principal or use it for issuance.
struct VerifiedDisplaySession<'a> {
    username: &'a str,
}

enum SessionObservation<'a> {
    Verified(VerifiedDisplaySession<'a>),
    NoMatch,
    Unavailable,
}

type HiddenFields<'a> = [(&'static str, &'a str); 7];

#[derive(Debug, Eq, PartialEq)]
enum FormIdentity<'a> {
    DisplayVerifiedUsername(&'a str),
    ShowExistingLoginOptions,
}

/// The renderer must escape all text and use the exact legacy encoding for
/// any continuation URL. This plan has no HTML, callback or approval effect.
#[derive(Debug, Eq, PartialEq)]
struct DisplayPlan<'a> {
    status: u16,
    hidden_fields: HiddenFields<'a>,
    identity: FormIdentity<'a>,
    show_signup_continuation: bool,
}

#[derive(Debug, Eq, PartialEq)]
enum GetPlan<'a> {
    Refuse(ProtocolError),
    Unavailable,
    DisplayOnly(DisplayPlan<'a>),
}

fn presentation<'a>(request: RequestObservation<'a>, session: SessionObservation<'a>) -> GetPlan<'a> {
    let request = match request {
        RequestObservation::Refused(error) => return GetPlan::Refuse(error),
        RequestObservation::Unavailable => return GetPlan::Unavailable,
        RequestObservation::Validated(request) => request,
    };
    let (identity, show_signup_continuation) = match session {
        SessionObservation::Verified(session) => (
            FormIdentity::DisplayVerifiedUsername(session.username), false
        ),
        SessionObservation::NoMatch => (FormIdentity::ShowExistingLoginOptions, true),
        SessionObservation::Unavailable => return GetPlan::Unavailable,
    };
    // Fixed order from authorize_request; exclude username and all other
    // input fields. None challenge is represented as an empty hidden value.
    let hidden_fields = [
        ("response_type", "code"),
        ("client_id", request.client_id),
        ("redirect_uri", request.redirect_uri),
        ("scope", request.scope),
        ("state", request.state),
        ("code_challenge", request.code_challenge.unwrap_or("")),
        ("code_challenge_method", request.code_challenge_method),
    ];
    GetPlan::DisplayOnly(DisplayPlan {
        status: 200, hidden_fields, identity, show_signup_continuation,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PostPlan {
    Refuse(ProtocolError),
    Unavailable,
    /// Existing verified session must be re-bound to the real trusted
    /// authorization input. No principal or grant is returned here.
    ContinueToTrustedSessionCheck,
    /// Existing credential validation must run, not an anonymous/default
    /// owner fallback. This plan does not accept or process credentials.
    ContinueToExistingCredentialValidation,
}

fn post_preflight(
    request: RequestObservation<'_>,
    consent_value: Option<&str>,
    session: SessionObservation<'_>,
) -> PostPlan {
    match request {
        RequestObservation::Refused(error) => return PostPlan::Refuse(error),
        RequestObservation::Unavailable => return PostPlan::Unavailable,
        RequestObservation::Validated(_) => {}
    }
    // Existing authorize() validates request before consent, then chooses
    // session vs. credential verification. A display plan is never consent.
    if consent_value != Some("allow") {
        return PostPlan::Refuse(CONSENT_REQUIRED);
    }
    match session {
        SessionObservation::Verified(_) => PostPlan::ContinueToTrustedSessionCheck,
        SessionObservation::NoMatch => PostPlan::ContinueToExistingCredentialValidation,
        SessionObservation::Unavailable => PostPlan::Unavailable,
    }
}

#[cfg(test)]
#[path = "oauth_consent_preflight_tests.rs"]
mod tests;
