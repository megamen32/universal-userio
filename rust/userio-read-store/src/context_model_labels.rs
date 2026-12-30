//! Immutable public model-label configuration from the existing trusted startup.
//! Only the two public label strings may be supplied. No environment reader,
//! model/network operation, credential handling, authority or readiness signal.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TrustedPublicModelLabelSnapshot<'a> {
    /// The caller could not establish the deployment's public label facts.
    /// This does not imply either label is unset.
    Unavailable,
    /// The caller supplies both selections; None is a verified absent value,
    /// not an unknown selection. These must be public model labels only.
    Known {
        text: Option<&'a str>,
        image: Option<&'a str>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ModelLabelSnapshotUnavailable;

/// Own the resolved labels once. No Default or arbitrary per-request fields.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PublicContextModelLabels {
    text: String,
    image: String,
}

fn public_label(value: Option<&str>, default: &str) -> String {
    // Existing Python os.environ.get(..., default).strip() or default. The
    // extra ASCII controls are Python whitespace, not Rust White_Space.
    let value = value
        .unwrap_or(default)
        .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{001c}'..='\u{001f}'));
    if value.is_empty() { default.to_owned() } else { value.to_owned() }
}

impl PublicContextModelLabels {
    pub(crate) fn from_startup_snapshot(
        snapshot: TrustedPublicModelLabelSnapshot<'_>,
    ) -> Result<Self, ModelLabelSnapshotUnavailable> {
        let TrustedPublicModelLabelSnapshot::Known { text, image } = snapshot else {
            return Err(ModelLabelSnapshotUnavailable);
        };
        Ok(Self {
            text: public_label(text, "MiniMax-M2.7"),
            image: public_label(image, "MiniMax-M3.1-Flash"),
        })
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn image(&self) -> &str {
        &self.image
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn exact_existing_public_label_configuration_and_missing_snapshot() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/context_model_labels.json"
        )).unwrap();
        for case in cases.as_array().unwrap() {
            let input = if case["snapshot"] == true {
                TrustedPublicModelLabelSnapshot::Known {
                    text: case["text"].as_str(),
                    image: case["image"].as_str(),
                }
            } else {
                TrustedPublicModelLabelSnapshot::Unavailable
            };
            let result = PublicContextModelLabels::from_startup_snapshot(input);
            if case["snapshot"] == false {
                assert_eq!(result, Err(ModelLabelSnapshotUnavailable));
            } else {
                let labels = result.unwrap();
                assert_eq!(
                    json!({"text":labels.text(),"image":labels.image()}),
                    case["expected"],
                    "{}", case["name"]
                );
            }
        }
    }

    #[test]
    fn owned_labels_do_not_borrow_or_reread_configuration() {
        let mut input = "  fixture-text ".to_owned();
        let labels = PublicContextModelLabels::from_startup_snapshot(
            TrustedPublicModelLabelSnapshot::Known {
                text: Some(&input),
                image: None,
            }
        ).unwrap();
        input.clear();
        assert_eq!(labels.text(), "fixture-text");
        assert_eq!(labels.image(), "MiniMax-M3.1-Flash");
    }
}
