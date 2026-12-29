//! Pure routing: which single connector of an exact account may carry an
//! operation, given what each connector advertised and what the operator granted.

use crate::config::Binding;

/// One connector of an account with the outcome of its discovery
/// (`None`: discovery failed or was indeterminate).
pub struct Seen<'a> {
    pub binding: &'a Binding,
    pub caps: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    One(usize),
    Forbidden,
    Unsupported,
    Ambiguous,
    Unavailable,
}

impl Route {
    pub fn code(self) -> &'static str {
        match self {
            Route::One(_) => "ok",
            Route::Forbidden => "forbidden",
            Route::Unsupported => "unsupported_operation",
            Route::Ambiguous => "ambiguous_route",
            Route::Unavailable => "unavailable",
        }
    }
}

fn advertises(s: &Seen, op: &str) -> bool {
    s.caps.as_ref().map_or(false, |c| c.iter().any(|x| x == op))
}

fn allows(s: &Seen, op: &str) -> bool {
    s.binding.allow.iter().any(|x| x == op)
}

/// `seen` holds every connector of one account. The index in `One` is into `seen`.
/// Overlap and indeterminate discovery fail closed; unsupported never falls
/// through to another account or connector.
pub fn route(seen: &[Seen], op: &str) -> Route {
    if seen.is_empty() {
        return Route::Forbidden;
    }
    if !seen.iter().any(|s| allows(s, op)) {
        return Route::Forbidden;
    }
    if seen.iter().any(|s| s.caps.is_none()) {
        return Route::Unavailable;
    }
    let carriers: Vec<usize> = (0..seen.len()).filter(|&i| advertises(&seen[i], op)).collect();
    match carriers.as_slice() {
        [] => Route::Unsupported,
        [i] if allows(&seen[*i], op) => Route::One(*i),
        [_] => Route::Forbidden,
        _ => Route::Ambiguous,
    }
}

/// Status and usable operations of one account, for discovery output.
pub fn account_view(seen: &[Seen]) -> (&'static str, Vec<String>) {
    if seen.iter().any(|s| s.caps.is_none()) {
        return ("unavailable", Vec::new());
    }
    let mut ops: Vec<String> = seen
        .iter()
        .flat_map(|s| s.caps.clone().unwrap_or_default())
        .filter(|op| matches!(route(seen, op), Route::One(_)))
        .collect();
    ops.sort();
    ops.dedup();
    ("ready", ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(allow: &[&str]) -> Binding {
        Binding {
            account_ref: "a".into(),
            url: "http://h".into(),
            token_file: "t".into(),
            allow: allow.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn caps(c: &[&str]) -> Option<Vec<String>> {
        Some(c.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn routes() {
        let x = b(&["r", "w"]);
        let y = b(&["r", "w"]);
        let one = [Seen { binding: &x, caps: caps(&["r"]) }];
        assert_eq!(route(&one, "r"), Route::One(0));
        assert_eq!(route(&one, "w"), Route::Unsupported);
        assert_eq!(route(&one, "z"), Route::Forbidden);
        let two = [Seen { binding: &x, caps: caps(&["r"]) }, Seen { binding: &y, caps: caps(&["r", "w"]) }];
        assert_eq!(route(&two, "r"), Route::Ambiguous);
        assert_eq!(route(&two, "w"), Route::One(1));
        let lost = [Seen { binding: &x, caps: caps(&["r"]) }, Seen { binding: &y, caps: None }];
        assert_eq!(route(&lost, "r"), Route::Unavailable);
        assert_eq!(account_view(&two), ("ready", vec!["w".to_string()]));
    }
}
