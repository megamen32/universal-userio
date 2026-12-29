"""Project a declared capability collection; never choose or authorize a connector."""
from collections.abc import Mapping

from .rust_core_binding import CoreBindingError, evaluate_result


# REMOVE_AFTER 2027-02-21: remove this explicitly selected Python reference
# after packaged connector.normalize_capabilities parity and native cutover.
# A failed selected Rust evaluator never selects the Python reference.
def _python_reference(values):
    if not all(isinstance(value, str) for value in values):
        return {"valid": False}
    return {"valid": True, "capabilities": sorted(set(values))}


def project_capabilities(evaluate, declaration):
    # The HTTP contract is a JSON array. Preserve existing local adapters'
    # finite iterable collections (list, tuple, set, etc.), not bare strings,
    # byte sequences or mappings whose keys could masquerade as declarations.
    if isinstance(declaration, (Mapping, str, bytes, bytearray)):
        raise CoreBindingError()
    try:
        values = list(declaration)
    except (TypeError, ValueError):
        raise CoreBindingError() from None
    projection = (_python_reference(values) if evaluate is None else
                  evaluate_result(evaluate, "connector.normalize_capabilities", {"capabilities": values}))
    if (type(projection) is not dict or set(projection) != {"valid", "capabilities"}
            or projection["valid"] is not True or type(projection["capabilities"]) is not list
            or not all(isinstance(value, str) for value in projection["capabilities"])):
        raise CoreBindingError()
    capabilities = set(projection["capabilities"])
    # Crossing the core ABI cannot grant an invented operation or drop a
    # declaration. Selection and authorization still happen in the registry.
    try:
        exact = capabilities == set(values) and len(capabilities) == len(projection["capabilities"])
    except TypeError:
        raise CoreBindingError() from None
    if not exact:
        raise CoreBindingError()
    return capabilities
