"""One registered contact projection adapter, selected by the existing core mode."""
import re

from .rust_core_binding import CoreBindingError, evaluate_result, native_contact_evaluator_for


# REMOVE_AFTER 2027-02-21: retire the explicit Python reference mode for
# registered Telegram contacts after packaged contact.telegram_projection parity
# and the configured native core cutover. It is never a fallback for Rust.
def _python_reference(account_ref, requested_username, result):
    def username_valid(value):
        return (isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_]{1,32}", value)
                and re.search(r"[A-Za-z]", value))

    if not isinstance(account_ref, str) or not account_ref or not username_valid(requested_username):
        raise CoreBindingError()
    if not isinstance(result, dict):
        return {"valid": False}
    peer, username = result.get("peer_id"), result.get("username")
    if (not isinstance(peer, str) or not re.fullmatch(r"[1-9][0-9]{0,18}", peer)
            or not username_valid(username) or username.lower() != requested_username.lower()
            or any(key in result and result[key] != account_ref for key in ("account_ref", "account_id"))):
        return {"valid": False}
    name = result.get("name")
    if name is not None and not isinstance(name, str):
        return {"valid": False}
    return {"valid": True, "peer_id": peer, "username": username,
            "display_name": (name or "").strip() or f"@{username}"}


def _contact_input(account_ref, requested_username, result):
    return {"account_ref": account_ref, "requested_username": requested_username, "result": result}


def _checked_contact_projection(result, projection):
    if (type(result) is not dict or type(projection) is not dict
            or set(projection) != {"valid", "peer_id", "username", "display_name"}
            or projection["valid"] is not True
            or not all(type(projection[key]) is str and projection[key]
                       for key in ("peer_id", "username", "display_name"))
            or projection["peer_id"] != result.get("peer_id")
            or projection["username"] != result.get("username")):
        # Invalid or malformed correlated result is not proof of identity.
        # Never select the Python reference or another connector here.
        raise CoreBindingError()
    return projection


def project_registered_telegram_contact(evaluate, account_ref, requested_username, result):
    if evaluate is None:
        projection = _python_reference(account_ref, requested_username, result)
    else:
        companion = native_contact_evaluator_for(evaluate)
        if companion is not None:
            return project_registered_telegram_contact_direct(
                companion, account_ref, requested_username, result)
        projection = evaluate_result(evaluate, "contact.telegram_projection",
                                     _contact_input(account_ref, requested_username, result))
    return _checked_contact_projection(result, projection)


def project_registered_telegram_contact_direct(evaluate_one, account_ref, requested_username, result):
    """Typed direct object call; reuse the exact consumer-side result validation."""
    from .rust_core_binding import evaluate_direct_contact
    projection = evaluate_direct_contact(evaluate_one, account_ref, requested_username, result)
    return _checked_contact_projection(result, projection)


def project_registered_telegram_contact_object(evaluate_many, account_ref, requested_username, result):
    """One-operation object path for the same selected native contact consumer.

    It uses the same pure operation, payload and validation as the existing
    byte binding, without a mode switch, reference fallback or provider effect.
    """
    from .rust_core_binding import evaluate_batch
    projection = evaluate_batch(evaluate_many, [
        ("contact.telegram_projection", _contact_input(account_ref, requested_username, result)),
    ])[0]
    return _checked_contact_projection(result, projection)
