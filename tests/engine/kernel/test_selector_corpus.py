"""Coverage for engine.kernel.selector_corpus.

The corpus is data, so the assertions encode the properties the tier relies on:
size floors, ordering (the first match wins), case-insensitive uniqueness, and
the page-side probe contract that keeps a five-figure corpus affordable.
"""

from __future__ import annotations

import json
import re

import pytest

from engine.kernel import selector_corpus as module
from engine.kernel.selector_corpus import (
    FIELD_KINDS,
    build_field_selectors,
    build_probe_script,
    corpus_counts,
    probe_document,
    probe_frames,
)

pytestmark = pytest.mark.unit

TAG_START = re.compile(r"^([a-zA-Z]+|[.#\[][\w-]+)")

EXPECTED_TAGS = {
    "email": ("input", "form", "label"),
    "password": ("input",),
    "submit": ("button", "input", "a"),
    "next": ("button", "input", "a"),
}


@pytest.fixture(scope="module")
def corpus():
    return build_field_selectors()


# ── Size and shape ──────────────────────────────────────────────────────────


def test_every_field_role_is_covered(corpus):
    assert tuple(corpus) == FIELD_KINDS


def test_corpus_exceeds_the_expanded_floor(corpus):
    total = sum(len(selectors) for selectors in corpus.values())

    assert total >= 5000
    assert corpus_counts()["total"] == total


@pytest.mark.parametrize(
    "kind, floor",
    [("email", 1500), ("password", 1000), ("submit", 1000), ("next", 500)],
)
def test_each_field_clears_its_floor(corpus, kind, floor):
    assert len(corpus[kind]) >= floor


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_selectors_are_unique_case_insensitively(corpus, kind):
    selectors = corpus[kind]

    assert len(selectors) == len({selector.casefold() for selector in selectors})


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_selectors_are_trimmed_and_single_line(corpus, kind):
    for selector in corpus[kind]:
        assert selector
        assert selector == selector.strip()
        assert "\n" not in selector
        assert "\t" not in selector


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_selectors_are_structurally_valid(corpus, kind):
    problems = []
    for selector in corpus[kind]:
        if not TAG_START.match(selector):
            problems.append((selector, "does not start with a tag, class or id"))
        elif selector.count("[") != selector.count("]"):
            problems.append((selector, "unbalanced attribute brackets"))
        elif selector.count("(") != selector.count(")"):
            problems.append((selector, "unbalanced pseudo-class parentheses"))
        elif not selector.startswith("[") and not any(
            tag in selector for tag in EXPECTED_TAGS[kind]
        ):
            problems.append((selector, "does not reference the expected tag"))

    assert problems == []


# ── Ordering ────────────────────────────────────────────────────────────────


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_id_selectors_lead_every_field(corpus, kind):
    assert corpus[kind][0].startswith(("input#", "button#"))


def test_password_type_selector_precedes_the_test_id_families(corpus):
    selectors = corpus["password"]

    assert selectors.index("input[type='password']") < selectors.index(
        "input[data-testid='password']"
    )


def test_generic_structural_fallbacks_close_the_email_list(corpus):
    selectors = corpus["email"]

    assert selectors[-1] == "form input[type='text']"
    assert selectors[-2] == "form input[type='email']"


def test_email_corpus_carries_the_modern_identity_vocabulary(corpus):
    joined = " ".join(corpus["email"]).lower()

    for token in (
        "autocomplete='username webauthn'",
        "data-testid",
        "data-cy",
        "data-qa",
        "data-automation-id",
        "data-pw",
        "identifierid",
        "loginfmt",
        "i0116",
        "okta-signin-username",
        "clerk-identifier",
        "passkey",
        "sso-username",
        "saml-username",
        "idp-username",
        "email-or-username",
        "phone",
    ):
        assert token in joined, token


def test_password_corpus_covers_localised_and_modern_tokens(corpus):
    joined = " ".join(corpus["password"]).lower()

    for token in (
        "current-password",
        "passcode",
        "passphrase",
        "пароль",
        "senha",
        "contraseña",
        "mot de passe",
        "密码",
        "パスワード",
        "비밀번호",
        "wachtwoord",
        "şifre",
    ):
        assert token in joined, token


def test_submit_corpus_covers_oauth_and_passkey_controls(corpus):
    joined = " ".join(corpus["submit"]).lower()

    for token in (
        "data-provider='google'",
        "data-provider='passkey'",
        "accounts.google.com",
        "login.microsoftonline.com",
        "appleid.apple.com",
        "webauthn",
        "single sign-on",
        "aria-label*='security key'",
    ):
        assert token in joined, token


def test_next_corpus_covers_multi_step_vocabulary(corpus):
    joined = " ".join(corpus["next"]).lower()

    for token in ("next", "continue", "proceed", "forward", "wizard", "onboarding"):
        assert token in joined, token


# ── Probe script ────────────────────────────────────────────────────────────


def test_probe_script_embeds_the_ordered_corpus_and_kind():
    selectors = ["input#email", "input[type='email']"]

    script = build_probe_script(selectors, "email")

    assert json.dumps(selectors) in script
    assert json.dumps("email") in script
    assert "querySelector" in script
    assert "shadowRoot" in script
    assert script.strip().startswith("return (function")


def test_probe_script_keeps_non_ascii_selectors_readable():
    script = build_probe_script(["input[placeholder*='Пароль']"], "password")

    assert "Пароль" in script


# ── Probe behaviour ─────────────────────────────────────────────────────────


class _Element:
    def __init__(self, selector):
        self.selector = selector


class _Frame:
    def __init__(self, name):
        self.name = name


class _SwitchTo:
    def __init__(self, browser):
        self.browser = browser

    def default_content(self):
        self.browser.path = ()

    def frame(self, frame):
        self.browser.path = self.browser.path + (frame.name,)

    def parent_frame(self):
        self.browser.path = self.browser.path[:-1]


class _Browser:
    """Minimal driver double: one match table and one frame tree."""

    def __init__(self, documents, children=None):
        self.documents = documents
        self.children = children or {}
        self.path = ()
        self.switch_to = _SwitchTo(self)
        self.scripts = []

    def execute_script(self, script):
        self.scripts.append(script)
        match = self.documents.get(self.path)
        if not match:
            return None
        index, selector = match
        return [index, selector, _Element(selector)]

    def find_elements(self, by, tag):
        return [_Frame(name) for name in self.children.get(self.path, [])]


def test_probe_document_returns_the_match_tuple():
    browser = _Browser({(): (7, "input#email")})

    found = probe_document(browser, ["input#email"], "email")

    assert found is not None
    index, selector, element = found
    assert index == 7
    assert selector == "input#email"
    assert element.selector == "input#email"


def test_probe_document_ignores_malformed_results():
    class _Bad:
        def execute_script(self, script):
            return ["not-an-index", "input#email", _Element("input#email")]

    assert probe_document(_Bad(), ["input#email"], "email") is None


def test_probe_frames_prefers_the_earliest_corpus_entry_across_frames():
    browser = _Browser(
        documents={
            (): (60, "form input[type='email']"),
            ("frame-a",): (5, "input#email"),
        },
        children={(): ["frame-a"]},
    )

    found = probe_frames(browser, ["input#email"], "email")

    assert found is not None
    selector, element = found
    assert selector == "input#email"
    assert element.selector == "input#email"
    # The browser is left in the frame that produced the match.
    assert browser.path == ("frame-a",)


def test_probe_frames_prefers_the_top_document_on_a_tie():
    browser = _Browser(
        documents={(): (5, "input#email"), ("frame-a",): (5, "input#email")},
        children={(): ["frame-a"]},
    )

    found = probe_frames(browser, ["input#email"], "email")

    assert found is not None
    assert browser.path == ()


def test_probe_frames_returns_none_when_nothing_matches():
    browser = _Browser(documents={(): None}, children={(): ["frame-a"]})

    assert probe_frames(browser, ["input#email"], "email") is None


def test_probe_frames_propagates_root_transport_errors():
    class _Broken:
        switch_to = None

        def execute_script(self, script):
            raise RuntimeError("script evaluation unavailable")

    with pytest.raises(RuntimeError):
        probe_frames(_Broken(), ["input#email"], "email")


def test_probe_frames_tolerates_a_broken_frame():
    class _BrowserWithBrokenFrame(_Browser):
        def find_elements(self, by, tag):
            return [_Frame("frame-a")]

        def execute_script(self, script):
            if self.path == ("frame-a",):
                raise RuntimeError("detached frame")
            return super().execute_script(script)

    browser = _BrowserWithBrokenFrame(documents={(): (9, "input#email")})

    found = probe_frames(browser, ["input#email"], "email")

    assert found is not None
    assert found[0] == "input#email"


def test_probe_uses_the_run_sync_bridge():
    calls = []

    def run_sync(value):
        calls.append(value)
        return value

    browser = _Browser({(): (1, "input#email")})

    probe_frames(browser, ["input#email"], "email", run_sync=run_sync)

    assert calls


def test_module_exposes_the_field_kinds_it_builds():
    assert module.FIELD_KINDS == FIELD_KINDS
