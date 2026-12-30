"""Offline legacy OAuth display and preflight ordering; no issuance or redirect."""
from html.parser import HTMLParser
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import parse_qsl, urlsplit

from universal_userio.oauth import OAuthError, OAuthProvider

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/oauth_consent_preflight.json"


class DisplayParser(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.hidden = []
        self.show_username = False
        self.show_login = False
        self.signup_fields = None

    def handle_starttag(self, tag, attrs):
        values = dict(attrs)
        if tag == "input" and values.get("type") == "hidden":
            self.hidden.append([values["name"], values["value"]])
        if tag == "input" and values.get("name") == "username":
            self.show_login = True
        if tag == "a" and values.get("href", "").startswith("/signup?"):
            next_path = dict(parse_qsl(urlsplit(values["href"]).query))["next"]
            assert urlsplit(next_path).path == "/authorize"
            self.signup_fields = [list(pair) for pair in parse_qsl(
                urlsplit(next_path).query, keep_blank_values=True)]


def reference():
    good = "https://fixture.invalid/callback?a=1"
    client = {"redirect_uris": [good], "token_endpoint_auth_method": "client_secret_basic"}
    provider = OAuthProvider(SimpleNamespace(oauth_client=lambda _: client))
    request = provider.authorize_request({
        "response_type": "code", "client_id": "fictional-client", "redirect_uri": good,
        "state": "fictional state & é", "username": "not-a-hidden-field",
    })
    display = []
    for signed_in in (False, True):
        # Fictional display-only name, no actual session or account lookup.
        name = "fictional <name>"
        principal = SimpleNamespace(username=name) if signed_in else None
        html = provider.authorization_form(request, principal, login_html="<p>fictional options</p>").decode()
        parser = DisplayParser()
        parser.feed(html)
        assert ("fictional &lt;name&gt;" in html) == signed_in
        assert ("fictional options" in html) == (not signed_in)
        assert ("not-a-hidden-field" not in html)
        display.append({"signed_in": signed_in, "hidden": parser.hidden,
                        "show_login": parser.show_login, "signup_fields": parser.signup_fields,
                        "display_name": name if signed_in else None})

    class StopBeforeExistingCredentialCheck(Exception):
        pass
    class StopBeforeIssuance(Exception):
        pass

    def credentials(*args):
        raise StopBeforeExistingCredentialCheck()
    def issuance(**kwargs):
        raise StopBeforeIssuance()
    # Existing delegate boundaries are sentinels, never actual effects.
    provider = OAuthProvider(SimpleNamespace(oauth_client=lambda _: client,
                                             authenticate_credentials=credentials,
                                             create_oauth_code=issuance))
    rows = []
    for valid, consent, session in (
        (False, None, False), (False, "allow", True),
        (True, None, True), (True, "deny", False), (True, "Allow", True),
        (True, "allow", False), (True, "allow", True),
    ):
        values = {"response_type": "code" if valid else "fictional-invalid",
                  "client_id": "fictional-client", "redirect_uri": good}
        if consent is not None:
            values["consent"] = consent
        # The sentinel will stop before code creation. No real user identity.
        principal = SimpleNamespace(user_id="fictional-observation") if session else None
        try:
            provider.authorize(values, principal)
        except OAuthError as error:
            result = {"error": [error.error, error.description, error.status]}
        except StopBeforeExistingCredentialCheck:
            result = {"next": "credential_validation"}
        except StopBeforeIssuance:
            result = {"next": "trusted_session_check"}
        else:
            raise AssertionError("unexpected effect result")
        rows.append({"valid_request": valid, "consent": consent, "session": session, "outcome": result})
    return {"display": display, "post": rows}


def test_actual_legacy_oauth_consent_preflight_fixture():
    assert json.loads(FIXTURE.read_text()) == reference()


if __name__ == "__main__":
    FIXTURE.write_text(json.dumps(reference(), ensure_ascii=False, indent=2) + "\n")
