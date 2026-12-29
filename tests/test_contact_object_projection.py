"""One real contact projection through the object path, never a fake batch."""
import json

import pytest

from universal_userio.contact_projection import (
    project_registered_telegram_contact,
    project_registered_telegram_contact_object,
)
from universal_userio.rust_core_binding import CoreBindingError


ACCOUNT = "telegram:123"
USERNAME = "fixture"
RESULT = {"peer_id":"456", "username":"fixture", "name":"  Synthetic 🚀  "}
PROJECTION = {"valid":True, "peer_id":"456", "username":"fixture", "display_name":"Synthetic 🚀"}


def test_one_object_contact_has_same_request_projection_and_validator():
    seen = []

    def bytes_native(raw):
        request = json.loads(raw)
        seen.append((request["operation"], request["input"]))
        return json.dumps({"version":1,"request_id":request["request_id"],
                           "ok":True,"result":PROJECTION}).encode()

    def object_native(requests):
        assert len(requests) == 1
        request = requests[0]
        seen.append((request["operation"], request["input"]))
        return [{"version":1,"request_id":request["request_id"],
                 "ok":True,"result":PROJECTION}]

    prior = project_registered_telegram_contact(bytes_native, ACCOUNT, USERNAME, RESULT)
    direct = project_registered_telegram_contact_object(object_native, ACCOUNT, USERNAME, RESULT)
    assert direct == prior == project_registered_telegram_contact(None, ACCOUNT, USERNAME, RESULT)
    assert seen == [("contact.telegram_projection", {"account_ref":ACCOUNT,
                    "requested_username":USERNAME,"result":RESULT})] * 2


@pytest.mark.parametrize("projection", [
    {"valid":False},
    {**PROJECTION,"peer_id":"789"},
    {**PROJECTION,"username":"other"},
    {**PROJECTION,"valid":1},
])
def test_object_contact_never_accepts_unverified_native_projection(projection):
    seen = []

    def many(requests):
        seen.append(requests)
        return [{"version":1,"request_id":requests[0]["request_id"],
                 "ok":True,"result":projection}]

    with pytest.raises(CoreBindingError, match="^unknown$"):
        project_registered_telegram_contact_object(many, ACCOUNT, USERNAME, RESULT)
    assert len(seen) == 1


def test_object_contact_does_not_fall_back_to_reference_on_binding_error():
    def unavailable(_):
        raise RuntimeError("PRIVATE")
    with pytest.raises(CoreBindingError, match="^unknown$"):
        project_registered_telegram_contact_object(unavailable, ACCOUNT, USERNAME, RESULT)
