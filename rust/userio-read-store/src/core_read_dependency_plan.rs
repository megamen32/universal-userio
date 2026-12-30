//! Pure, private read-core dependency planning from reported facts only.
//! Voice workers and optional release identity are not read prerequisites.
//! A complete report is not trusted admission, a schema check, bound effects,
//! or service readiness. No runtime, I/O, listener or credential work here.

use crate::read_startup_config::ReadDependencyState;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReportedCoreReadFacts {
    pub(crate) store_and_schema: bool,
    pub(crate) admission_boundary: bool,
    pub(crate) same_store_read_effects: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadCoreRequirement {
    StoreAndSchema,
    AdmissionBoundary,
    SameStoreReadEffects,
}

impl ReadCoreRequirement {
    fn label(self) -> &'static str {
        match self {
            Self::StoreAndSchema => "store_and_schema",
            Self::AdmissionBoundary => "admission_boundary",
            Self::SameStoreReadEffects => "same_store_read_effects",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CoreReadDependencyPlan {
    missing: Vec<ReadCoreRequirement>,
}

impl CoreReadDependencyPlan {
    pub(crate) fn from_reports(facts: ReportedCoreReadFacts) -> Self {
        let missing = [
            (facts.store_and_schema, ReadCoreRequirement::StoreAndSchema),
            (
                facts.admission_boundary,
                ReadCoreRequirement::AdmissionBoundary,
            ),
            (
                facts.same_store_read_effects,
                ReadCoreRequirement::SameStoreReadEffects,
            ),
        ]
        .into_iter()
        .filter_map(|(reported, requirement)| (!reported).then_some(requirement))
        .collect();
        Self { missing }
    }

    pub(crate) fn missing(&self) -> &[ReadCoreRequirement] {
        &self.missing
    }

    /// Even an empty list of missing reports does not certify the underlying
    /// facts. The existing private startup and bootstrap keep readiness
    /// unavailable until trusted runtime composition actually verifies it.
    pub(crate) fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn mandatory_reports_are_independent_and_never_grant_readiness() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/core_read_dependency_plan.json"
        ))
        .unwrap();
        let cases = fixture["core_cases"].as_array().unwrap();
        assert_eq!(cases.len(), 8);
        for case in cases {
            let facts = &case["reported"];
            let plan = CoreReadDependencyPlan::from_reports(ReportedCoreReadFacts {
                store_and_schema: facts["store_and_schema"].as_bool().unwrap(),
                admission_boundary: facts["admission_boundary"].as_bool().unwrap(),
                same_store_read_effects: facts["same_store_read_effects"].as_bool().unwrap(),
            });
            assert_eq!(
                plan.missing()
                    .iter()
                    .map(|requirement| requirement.label())
                    .collect::<Vec<_>>(),
                case["missing"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| value.as_str().unwrap())
                    .collect::<Vec<_>>(),
                "{}",
                case["name"]
            );
            assert_eq!(plan.dependency_state(), ReadDependencyState::Unverified);
        }
        let missing = CoreReadDependencyPlan::from_reports(ReportedCoreReadFacts::default());
        assert_eq!(
            missing.missing(),
            &[
                ReadCoreRequirement::StoreAndSchema,
                ReadCoreRequirement::AdmissionBoundary,
                ReadCoreRequirement::SameStoreReadEffects,
            ]
        );
    }
}
