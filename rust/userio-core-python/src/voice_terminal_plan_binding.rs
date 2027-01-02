use pyo3::prelude::*;

#[pyfunction]
#[pyo3(signature=(reason,host_answered,explicit))]
pub(super) fn voice_terminal_plan(
    reason: &str,
    host_answered: Option<bool>,
    explicit: bool,
) -> (Option<&'static str>, &'static str) {
    userio_core::voice_terminal_plan(reason, host_answered, explicit)
}
