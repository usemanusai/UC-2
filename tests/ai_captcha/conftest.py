"""Shared fixtures for the CAPTCHA suite."""

from __future__ import annotations

import pytest

from engine.utils import ai_models


@pytest.fixture(autouse=True)
def _isolate_model_catalog(monkeypatch, tmp_path):
    """Keep every test's live-model catalogue in its own temp file."""
    monkeypatch.setenv(ai_models.CATALOG_PATH_ENV, str(tmp_path / "ai_models.json"))
