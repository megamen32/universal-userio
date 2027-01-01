//! Read-only aggregate poll observations from an already authorized history page.
//! No connector lookup, provider effect, voter lookup, clock or database I/O.
//! The caller owns authorization, canonical identity resolution, observation
//! time, and the atomic persistence of the validated record.
use crate::command::keys;
use serde_json::{json, Number, Value};

/// Canonical scope obtained from the caller's existing identity resolution.
/// Never construct these coordinates solely from the untrusted history item.
/// Local message IDs may be legacy aliases; do not rederive them from peer IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollObservationScope<'a> {
    pub user_id: &'a str,
    pub account_ref: &'a str,
    pub conversation_id: &'a str,
    pub peer_id: &'a str,
    pub channel: &'a str,
    pub message_id: &'a str,
    pub provider_message_id: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
struct AggregateOption<'a> {
    text: &'a str,
    votes: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PollObservation<'a> {
    scope: PollObservationScope<'a>,
    message_at: &'a Number,
    observed_at: &'a Number,
    question: &'a str,
    options: Vec<AggregateOption<'a>>,
    total_voters: Option<u64>,
}

impl<'a> PollObservation<'a> {
    /// An absent poll is no observation, never evidence to erase a previous
    /// result. A present null, missing count, or extra aggregate field rejects
    /// the item. Unknown counts are explicitly null, not zero.
    pub fn parse(
        scope: PollObservationScope<'a>,
        item: &'a Value,
        observed_at: &'a Value,
    ) -> Result<Option<Self>, &'static str> {
        let source = item
            .get("source")
            .and_then(Value::as_object)
            .ok_or("invalid_poll_scope")?;
        if scope.user_id.is_empty() {
            return Err("invalid_poll_scope");
        }
        for (key, expected) in [
            ("account_ref", scope.account_ref),
            ("conversation_id", scope.conversation_id),
            ("peer_id", scope.peer_id),
            ("channel", scope.channel),
            ("message_id", scope.message_id),
            ("provider_message_id", scope.provider_message_id),
        ] {
            if expected.is_empty() || source.get(key).and_then(Value::as_str) != Some(expected) {
                return Err("invalid_poll_scope");
            }
        }
        let Some(poll) = item.get("poll") else {
            return Ok(None);
        };
        let message_at = timestamp(&item["at"])?;
        let observed_at = timestamp(observed_at)?;
        if !keys(poll, &["question", "options", "total_voters"]) {
            return Err("invalid_poll_observation");
        }
        let question = poll["question"]
            .as_str()
            .ok_or("invalid_poll_observation")?;
        let rows = poll["options"]
            .as_array()
            .ok_or("invalid_poll_observation")?;
        let mut options = Vec::with_capacity(rows.len());
        for row in rows {
            if !keys(row, &["text", "votes"]) {
                return Err("invalid_poll_observation");
            }
            options.push(AggregateOption {
                text: row["text"].as_str().ok_or("invalid_poll_observation")?,
                votes: count(&row["votes"])?,
            });
        }
        // Unlike a poll draft, the provider observation can be partial.
        // Do not infer missing values, deduplicate options or impose draft
        // validation, such as a minimum option count or distinct labels.
        Ok(Some(Self {
            scope,
            message_at,
            observed_at,
            question,
            options,
            total_voters: count(&poll["total_voters"])?,
        }))
    }

    /// Borrow the immutable caller-validated scope and original JSON times.
    pub fn scope(&self) -> PollObservationScope<'a> {
        self.scope
    }

    pub fn message_at(&self) -> &'a Number {
        self.message_at
    }

    pub fn observed_at(&self) -> &'a Number {
        self.observed_at
    }

    /// The existing aggregate poll shape is unchanged for the read projection.
    pub fn aggregate(&self) -> Value {
        let options: Vec<_> = self
            .options
            .iter()
            .map(|row| json!({"text": row.text, "votes": row.votes}))
            .collect();
        json!({"question": self.question, "options": options,
               "total_voters": self.total_voters})
    }

    /// Pure proposed persistence record. Only scoped message coordinates,
    /// supplied timestamps and aggregate fields survive. No author or voter
    /// lists and no provider acknowledgement are copied from the page.
    pub fn record(&self) -> Value {
        json!({
            "scope": {
                "user_id": self.scope.user_id,
                "account_ref": self.scope.account_ref,
                "conversation_id": self.scope.conversation_id,
                "peer_id": self.scope.peer_id,
                "channel": self.scope.channel,
                "message_id": self.scope.message_id,
                "provider_message_id": self.scope.provider_message_id,
            },
            "message_at": self.message_at,
            "observed_at": self.observed_at,
            "poll": self.aggregate(),
        })
    }
}

/// Pure fresh-history result projection. The enclosing admitted caller owns
/// the scope and local receipt time. This operation grants no read/storage
/// permission and returns no identity or timestamp fields to the message.
pub(crate) fn project_fresh(input: &Value) -> Result<Value, &'static str> {
    if !keys(input, &["scope", "item", "observed_at"])
        || !keys(&input["scope"], &["user_id", "account_ref", "conversation_id",
            "peer_id", "channel", "message_id", "provider_message_id"])
        || !keys(&input["item"], &["source", "at", "poll"])
    {
        return Err("invalid_poll_observation");
    }
    let raw = &input["scope"];
    let field = |key: &str| raw[key].as_str().ok_or("invalid_poll_scope");
    let scope = PollObservationScope {
        user_id: field("user_id")?,
        account_ref: field("account_ref")?,
        conversation_id: field("conversation_id")?,
        peer_id: field("peer_id")?,
        channel: field("channel")?,
        message_id: field("message_id")?,
        provider_message_id: field("provider_message_id")?,
    };
    if scope.channel != "telegram" {
        return Err("invalid_poll_scope");
    }
    let observation = PollObservation::parse(scope, &input["item"], &input["observed_at"])?
        .ok_or("invalid_poll_observation")?;
    Ok(json!({"poll": observation.aggregate()}))
}

fn count(value: &Value) -> Result<Option<u64>, &'static str> {
    if value.is_null() {
        Ok(None)
    } else {
        value.as_u64().map(Some).ok_or("invalid_poll_observation")
    }
}

fn timestamp(value: &Value) -> Result<&Number, &'static str> {
    value
        .as_number()
        .filter(|n| n.as_f64().is_some_and(|t| t.is_finite() && t > 0.0))
        .ok_or("invalid_poll_timestamp")
}

#[path = "poll_history_page.rs"]
mod history_page;

#[cfg(test)]
#[path = "poll_history_page_tests.rs"]
mod page_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> PollObservationScope<'static> {
        PollObservationScope {
            user_id: "synthetic-user",
            account_ref: "telegram:123",
            conversation_id: "synthetic-room",
            peer_id: "67890",
            channel: "telegram",
            message_id: "legacy:77",
            provider_message_id: "77",
        }
    }

    fn item() -> Value {
        json!({
            "source": {"account_ref": "telegram:123",
                "conversation_id": "synthetic-room", "peer_id": "67890",
                "channel": "telegram", "message_id": "legacy:77",
                "provider_message_id": "77", "direction": "incoming"},
            "author": {"id": "synthetic-author"},
            "at": 1700000077,
            "poll": {"question": " Какой сезон? ", "options": [
                {"text": " Весна ", "votes": 0}, {"text": "秋", "votes": null}],
                "total_voters": 5},
        })
    }

    #[test]
    fn fresh_command_returns_only_exact_aggregate_and_refuses_foreign_scope() {
        let item = item();
        let mut source = item["source"].clone();
        source.as_object_mut().unwrap().remove("direction");
        let mut scope = source.clone();
        scope["user_id"] = json!("synthetic-user");
        let mut request = json!({
            "version": 1, "request_id": "poll-fixture",
            "operation": "history.project_poll_observation",
            "input": {"scope": scope, "item": {"source":source,
                "at": item["at"], "poll": item["poll"]},
                "observed_at": 1700000088.125},
        });
        let result = crate::command::execute_pure(&request);
        assert_eq!(result, json!({"version":1,"request_id":"poll-fixture",
            "ok":true,"result":{"poll":item["poll"]}}));
        request["input"]["scope"]["account_ref"] = json!("foreign-account");
        assert_eq!(crate::command::execute_pure(&request)["error"]["code"],
            "invalid_poll_scope");
        request["input"]["scope"]["account_ref"] = json!("telegram:123");
        request["input"]["item"]["poll"]["voter_ids"] = json!(["fictional"]);
        assert_eq!(crate::command::execute_pure(&request)["error"]["code"],
            "invalid_poll_observation");
        request["input"]["item"]["poll"] = item["poll"].clone();
        request["input"]["observed_at"] = Value::Null;
        assert!(crate::command::execute_pure(&request)["ok"] == false);
    }

    #[test]
    fn exact_aggregate_and_distinct_timestamps_survive() {
        let input = item();
        let observed_at = json!(1700000088.125);
        let poll = PollObservation::parse(scope(), &input, &observed_at)
            .unwrap()
            .unwrap();
        assert_eq!(poll.aggregate(), input["poll"]);
        let record = poll.record();
        assert_eq!(record["message_at"], input["at"]);
        assert_eq!(record["observed_at"], observed_at);
        assert_eq!(record["scope"]["user_id"], "synthetic-user");
        assert_eq!(record["scope"]["message_id"], "legacy:77");
        assert_eq!(record["scope"]["provider_message_id"], "77");
        assert_eq!(record["poll"], input["poll"]);
        assert!(!record.to_string().contains("synthetic-author"));
        assert!(!record.to_string().contains("provider_read_acknowledged"));
    }

    #[test]
    fn unknown_and_partial_provider_results_are_not_draft_validation() {
        let mut input = item();
        input["poll"]["total_voters"] = Value::Null;
        input["poll"]["options"] = json!([
            {"text":"", "votes":null}, {"text":"equal", "votes":0},
            {"text":"equal", "votes":null}]);
        let observed = json!(8);
        let result = PollObservation::parse(scope(), &input, &observed)
            .unwrap()
            .unwrap();
        assert_eq!(result.aggregate(), input["poll"]);
        input["poll"]["options"] = json!([]);
        assert_eq!(
            PollObservation::parse(scope(), &input, &observed)
                .unwrap()
                .unwrap()
                .aggregate(),
            input["poll"]
        );
        input.as_object_mut().unwrap().remove("poll");
        assert!(PollObservation::parse(scope(), &input, &observed)
            .unwrap()
            .is_none());
        input["poll"] = Value::Null;
        assert!(PollObservation::parse(scope(), &input, &observed).is_err());
    }

    #[test]
    fn rejects_counts_or_voter_identities_outside_the_aggregate_contract() {
        let observed = json!(8);
        for bad in [json!(-1), json!(1.5), json!(false), json!("5")] {
            let mut input = item();
            input["poll"]["options"][0]["votes"] = bad.clone();
            assert!(PollObservation::parse(scope(), &input, &observed).is_err());
            let mut input = item();
            input["poll"]["total_voters"] = bad;
            assert!(PollObservation::parse(scope(), &input, &observed).is_err());
        }
        for key in ["voter_ids", "recent_voters"] {
            let mut input = item();
            input["poll"][key] = json!(["synthetic-voter"]);
            assert!(PollObservation::parse(scope(), &input, &observed).is_err());
            let mut input = item();
            input["poll"]["options"][0][key] = json!(["synthetic-voter"]);
            assert!(PollObservation::parse(scope(), &input, &observed).is_err());
        }
        let mut input = item();
        input["poll"]["options"][0]
            .as_object_mut()
            .unwrap()
            .remove("votes");
        assert!(PollObservation::parse(scope(), &input, &observed).is_err());
    }

    #[test]
    fn foreign_and_missing_scope_coordinates_are_rejected() {
        let observed = json!(8);
        for key in [
            "account_ref",
            "conversation_id",
            "peer_id",
            "channel",
            "message_id",
            "provider_message_id",
        ] {
            let mut input = item();
            input["source"][key] = json!("foreign");
            assert_eq!(
                PollObservation::parse(scope(), &input, &observed),
                Err("invalid_poll_scope")
            );
            input["source"].as_object_mut().unwrap().remove(key);
            assert_eq!(
                PollObservation::parse(scope(), &input, &observed),
                Err("invalid_poll_scope")
            );
        }
        let mut missing_user = scope();
        missing_user.user_id = "";
        assert_eq!(
            PollObservation::parse(missing_user, &item(), &observed),
            Err("invalid_poll_scope")
        );
    }

    #[test]
    fn timestamps_are_required_and_never_derived_from_each_other() {
        for bad in [json!(null), json!(0), json!(-1), json!("99"), json!(true)] {
            let mut input = item();
            input["at"] = bad.clone();
            let observed = json!(8);
            assert_eq!(
                PollObservation::parse(scope(), &input, &observed),
                Err("invalid_poll_timestamp")
            );
            assert_eq!(
                PollObservation::parse(scope(), &item(), &bad),
                Err("invalid_poll_timestamp")
            );
        }
    }
}
