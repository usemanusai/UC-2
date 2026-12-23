"""Coverage for engine.kernel.heuristics.

The module is a corpus, so the tests are integrity checks against the way the
matchers actually consume it: page text is lowercased and probed with substring
containment, and selectors are handed to a CSS engine one at a time. Each
assertion below therefore encodes a property the validator relies on, not a
restatement of the data.
"""

from __future__ import annotations

import re

import pytest

from engine.kernel.heuristics import (
    _ERROR_CSS_SELECTORS,
    _ERROR_TEXT_PATTERNS,
    _HEURISTIC_SELECTORS,
)

pytestmark = pytest.mark.unit

FIELD_KINDS = ("email", "password", "submit", "next")
ERROR_KINDS = ("invalid_credentials", "captcha_error")

#: The corpus mixes simple, descendant, attribute, and pseudo-class selectors,
#: so validity is checked structurally rather than by one fixed shape.
TAG_START = re.compile(r"^([a-zA-Z]+|[.#\[][\w-]+)")


def matches(kind: str, text: str) -> bool:
    """Replicate the production matcher: lowercased substring containment."""
    lowered = text.lower()
    return any(pattern in lowered for pattern in _ERROR_TEXT_PATTERNS[kind])


def iter_selectors():
    for kind, selectors in _HEURISTIC_SELECTORS.items():
        for selector in selectors:
            yield kind, selector


# ── Field corpus ────────────────────────────────────────────────────────────


def test_every_field_kind_is_covered():
    assert set(_HEURISTIC_SELECTORS) == set(FIELD_KINDS)


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_each_field_has_a_useful_number_of_selectors(kind):
    assert len(_HEURISTIC_SELECTORS[kind]) >= 10


def test_corpus_clears_the_expanded_floor():
    # The tier is a breadth play: a page that defeats a few hundred generic
    # selectors is exactly the page a five-figure corpus is meant to catch.
    total = sum(len(selectors) for selectors in _HEURISTIC_SELECTORS.values())

    assert total >= 5000


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_field_selectors_are_unique_case_insensitively(kind):
    selectors = _HEURISTIC_SELECTORS[kind]

    # Both matchers compare case-insensitively, so a case variant would be a
    # wasted probe pass rather than extra reach.
    assert len(selectors) == len({selector.casefold() for selector in selectors})


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_field_selectors_are_trimmed_and_single_line(kind):
    for selector in _HEURISTIC_SELECTORS[kind]:
        assert selector
        assert selector == selector.strip()
        assert "\n" not in selector
        assert "\t" not in selector


def test_every_selector_is_structurally_valid():
    problems = []
    for kind, selector in iter_selectors():
        if not TAG_START.match(selector):
            problems.append((kind, selector, "does not start with a tag, class or id"))
        elif selector.count("[") != selector.count("]"):
            problems.append((kind, selector, "unbalanced attribute brackets"))
        elif selector.count("(") != selector.count(")"):
            problems.append((kind, selector, "unbalanced pseudo-class parentheses"))

    assert problems == []


@pytest.mark.parametrize("kind", FIELD_KINDS)
def test_field_selectors_reference_the_expected_tag(kind):
    expected_tags = {
        "email": ("input", "form", "label"),
        "password": ("input",),
        "submit": ("button", "input", "a"),
        "next": ("button", "input", "a"),
    }[kind]

    for selector in _HEURISTIC_SELECTORS[kind]:
        if selector.startswith("["):
            # Attribute-only selectors carry the intent in the attribute name.
            continue
        assert any(tag in selector for tag in expected_tags), selector


def test_email_selectors_cover_common_identity_vocabulary():
    joined = " ".join(_HEURISTIC_SELECTORS["email"]).lower()

    for token in ("email", "username", "user", "login"):
        assert token in joined


def test_password_selectors_cover_the_common_vocabulary():
    joined = " ".join(_HEURISTIC_SELECTORS["password"]).lower()

    for token in ("password", "passwd", "pass", "pwd", "пароль", "senha"):
        assert token in joined

    # Localised entries ("пароль", "senha", "member_pw") intentionally carry no
    # English token, so the corpus as a whole is what must stay coherent.
    assert len(_HEURISTIC_SELECTORS["password"]) >= 100


def test_submit_selectors_cover_common_button_vocabulary():
    joined = " ".join(_HEURISTIC_SELECTORS["submit"]).lower()

    for token in ("submit", "login", "signin", "sign-in"):
        assert token in joined


def test_next_selectors_cover_multi_step_vocabulary():
    joined = " ".join(_HEURISTIC_SELECTORS["next"]).lower()

    for token in ("next", "continue", "proceed"):
        assert token in joined


# ── Error corpora ───────────────────────────────────────────────────────────


def test_error_corpora_cover_both_kinds():
    assert set(_ERROR_TEXT_PATTERNS) == set(ERROR_KINDS)
    assert set(_ERROR_CSS_SELECTORS) == set(ERROR_KINDS)


@pytest.mark.parametrize("kind", ERROR_KINDS)
def test_error_text_patterns_are_plain_lowercase_fragments(kind):
    for pattern in _ERROR_TEXT_PATTERNS[kind]:
        assert pattern
        assert pattern == pattern.lower()
        assert "[" not in pattern
        assert "\\" not in pattern


@pytest.mark.parametrize("kind", ERROR_KINDS)
def test_error_text_patterns_are_unique(kind):
    patterns = _ERROR_TEXT_PATTERNS[kind]

    assert len(patterns) == len({pattern.casefold() for pattern in patterns})


@pytest.mark.parametrize("kind", ERROR_KINDS)
def test_error_css_selectors_are_unique_and_trimmed(kind):
    selectors = _ERROR_CSS_SELECTORS[kind]

    assert len(selectors) == len({selector.casefold() for selector in selectors})
    for selector in selectors:
        assert selector and selector == selector.strip()


@pytest.mark.parametrize("kind", ERROR_KINDS)
def test_error_css_selectors_are_class_or_attribute_based(kind):
    for selector in _ERROR_CSS_SELECTORS[kind]:
        assert selector.startswith((".", "[", "#", "div", "span", "p", "form", "label")), selector


@pytest.mark.parametrize(
    "sample",
    [
        "Invalid email or password",
        "Incorrect username or password.",
        "The password you entered is incorrect",
        "Wrong password",
        "Account not found",
        "Неверный пароль",
        "Falsches Passwort",
        "密码错误",
        "パスワードが正しくありません",
        "Mot de passe incorrect",
    ],
)
def test_invalid_credential_patterns_match_real_copy(sample):
    assert matches("invalid_credentials", sample)


@pytest.mark.parametrize(
    "sample",
    [
        "Please verify you are human",
        "Complete the captcha to continue",
        "Captcha verification failed",
        "Human verification required",
        "보안 문자",
    ],
)
def test_captcha_patterns_match_real_copy(sample):
    assert matches("captcha_error", sample)


def test_patterns_do_not_fire_on_a_success_message():
    benign = "Welcome back! You are signed in."

    assert not matches("invalid_credentials", benign)
    assert not matches("captcha_error", benign)


def test_invalid_credential_patterns_do_not_match_captcha_copy():
    assert not matches("invalid_credentials", "Please verify you are human")


def test_error_selectors_cover_alert_roles():
    joined = " ".join(
        selector for kind in ERROR_KINDS for selector in _ERROR_CSS_SELECTORS[kind]
    ).lower()

    assert "alert" in joined
    assert "error" in joined


def test_error_selectors_cover_framework_conventions():
    joined = " ".join(_ERROR_CSS_SELECTORS["invalid_credentials"]).lower()

    for token in ("ant-alert", "muialert", "el-message", "invalid-feedback", "help-block"):
        assert token in joined
