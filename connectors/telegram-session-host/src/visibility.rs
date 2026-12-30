use std::collections::HashMap;

/// Returns an account only when the presented UserIO key belongs to its consumer.
pub(super) fn visible<'a>(
    accounts: &'a HashMap<String, String>,
    account_ref: &'a str,
    key: &str,
) -> Option<&'a str> {
    (accounts
        .get(account_ref)
        .is_some_and(|consumer| consumer == key))
    .then_some(account_ref)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumers_key_sees_its_account() {
        let accounts = HashMap::from([(String::from("telegram:42"), String::from("autogram"))]);
        assert_eq!(
            visible(&accounts, "telegram:42", "autogram"),
            Some("telegram:42")
        );
    }

    #[test]
    fn another_key_does_not_see_the_account() {
        let accounts = HashMap::from([(String::from("telegram:42"), String::from("autogram"))]);
        assert_eq!(visible(&accounts, "telegram:42", "other"), None);
    }
}
