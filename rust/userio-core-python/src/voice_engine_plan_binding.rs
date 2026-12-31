use pyo3::prelude::*;
use userio_core::VoiceEnginePlan;

#[pyfunction]
#[pyo3(signature=(mode,prepared,guest,qa,incoming,context,session,fast_enabled,answer_gate,matrix,secretary))]
#[allow(clippy::too_many_arguments)]
pub(super) fn voice_engine_plan(
    mode: Option<&str>,
    prepared: bool,
    guest: bool,
    qa: bool,
    incoming: bool,
    context: bool,
    session: bool,
    fast_enabled: bool,
    answer_gate: bool,
    matrix: bool,
    secretary: bool,
) -> VoiceEnginePlan {
    userio_core::voice_engine_plan(
        mode,
        prepared,
        guest,
        qa,
        incoming,
        context,
        session,
        fast_enabled,
        answer_gate,
        matrix,
        secretary,
    )
}
