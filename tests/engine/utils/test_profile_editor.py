"""Coverage for engine.utils.profile_editor.

Profiles are written before Chrome starts, so every assertion here reads the
Preferences file back off disk and verifies what Chrome would actually see.
"""

from __future__ import annotations

import json

import pytest

from engine.utils import profile_editor
from engine.utils.profile_editor import ProfileEditor, _deep_merge

pytestmark = pytest.mark.filesystem


def read_prefs(profile_dir):
    return json.loads((profile_dir / "Default" / "Preferences").read_text(encoding="utf-8"))


def test_seed_writes_the_default_preferences_file(tmp_path):
    editor = ProfileEditor(tmp_path / "profile")

    assert editor.seed() is True

    prefs = read_prefs(tmp_path / "profile")
    assert prefs["profile"]["default_content_setting_values"]["notifications"] == 2
    assert prefs["profile"]["default_content_setting_values"]["popups"] == 2
    assert prefs["profile"]["password_manager_enabled"] is False
    assert prefs["browser"]["check_default_browser"] is False
    assert prefs["signin"]["allowed"] is False
    assert prefs["translate"]["enabled"] is False
    assert prefs["session"]["restore_on_startup"] == 1
    assert prefs["extensions"]["ui"]["developer_mode"] is True


def test_seed_creates_nested_directories(tmp_path):
    editor = ProfileEditor(tmp_path / "a" / "b" / "c")

    assert editor.seed() is True
    assert (tmp_path / "a" / "b" / "c" / "Default" / "Preferences").is_file()


def test_seed_pins_extension_ids(tmp_path):
    editor = ProfileEditor(tmp_path / "profile", extension_ids=["abc123", "def456"])

    editor.seed()

    prefs = read_prefs(tmp_path / "profile")
    assert prefs["extensions"]["pinned_extensions"] == ["abc123", "def456"]
    assert prefs["extensions"]["toolbar"] == ["abc123", "def456"]


def test_seed_without_extensions_omits_the_pin_lists(tmp_path):
    editor = ProfileEditor(tmp_path / "profile")

    editor.seed()

    prefs = read_prefs(tmp_path / "profile")
    assert "pinned_extensions" not in prefs["extensions"]
    assert "toolbar" not in prefs["extensions"]


def test_seeding_a_second_profile_does_not_inherit_the_first_profiles_pins(tmp_path):
    """The template must not be mutated by a previous seed call."""
    ProfileEditor(tmp_path / "first", extension_ids=["pinned-solver"]).seed()
    ProfileEditor(tmp_path / "second").seed()

    second = read_prefs(tmp_path / "second")
    assert "pinned_extensions" not in second["extensions"]
    assert "toolbar" not in second["extensions"]
    assert "pinned_extensions" not in profile_editor._BASE_PREFS["extensions"]


def test_seed_overwrites_stale_preferences(tmp_path):
    editor = ProfileEditor(tmp_path / "profile")
    stale = tmp_path / "profile" / "Default"
    stale.mkdir(parents=True)
    (stale / "Preferences").write_text(json.dumps({"stale": True}), encoding="utf-8")

    editor.seed()

    prefs = read_prefs(tmp_path / "profile")
    assert "stale" not in prefs
    assert prefs["signin"]["allowed"] is False


def test_seed_leaves_no_temporary_file_behind(tmp_path):
    editor = ProfileEditor(tmp_path / "profile")

    editor.seed()

    leftovers = list((tmp_path / "profile" / "Default").glob("*.tmp"))
    assert leftovers == []


def test_seed_reports_failure_when_the_target_is_not_writable(tmp_path):
    blocker = tmp_path / "blocked"
    blocker.write_text("a file, not a directory", encoding="utf-8")
    editor = ProfileEditor(blocker)

    assert editor.seed() is False


def test_clear_removes_the_profile_directory(tmp_path):
    editor = ProfileEditor(tmp_path / "profile")
    editor.seed()

    assert editor.clear() is True
    assert not (tmp_path / "profile").exists()


def test_clear_on_an_absent_directory_is_successful(tmp_path):
    assert ProfileEditor(tmp_path / "never-created").clear() is True


def test_merge_prefs_applies_a_deep_overlay(tmp_path):
    ProfileEditor(tmp_path / "profile").seed()

    merged = ProfileEditor.merge_prefs(
        tmp_path / "profile",
        {"profile": {"default_content_setting_values": {"notifications": 1}}, "custom": {"flag": True}},
    )

    assert merged is True
    prefs = read_prefs(tmp_path / "profile")
    assert prefs["profile"]["default_content_setting_values"]["notifications"] == 1
    # Siblings of the merged key survive.
    assert prefs["profile"]["default_content_setting_values"]["popups"] == 2
    assert prefs["custom"] == {"flag": True}


def test_merge_prefs_on_a_missing_file_reports_failure(tmp_path):
    assert ProfileEditor.merge_prefs(tmp_path / "absent", {"x": 1}) is False


def test_merge_prefs_on_corrupt_json_reports_failure(tmp_path):
    prefs_dir = tmp_path / "profile" / "Default"
    prefs_dir.mkdir(parents=True)
    (prefs_dir / "Preferences").write_text("{not json", encoding="utf-8")

    assert ProfileEditor.merge_prefs(tmp_path / "profile", {"x": 1}) is False


def test_merge_prefs_replaces_scalars_with_dicts_and_vice_versa(tmp_path):
    ProfileEditor(tmp_path / "profile").seed()

    ProfileEditor.merge_prefs(
        tmp_path / "profile",
        {"session": 7, "new_key": {"nested": [1, 2, 3]}},
    )

    prefs = read_prefs(tmp_path / "profile")
    assert prefs["session"] == 7
    assert prefs["new_key"] == {"nested": [1, 2, 3]}


def test_deep_merge_is_recursive_and_in_place():
    base = {"a": {"b": 1, "c": 2}, "d": 3}
    _deep_merge(base, {"a": {"b": 9}, "e": 4})

    assert base == {"a": {"b": 9, "c": 2}, "d": 3, "e": 4}


def test_deep_merge_overwrites_a_scalar_with_a_mapping():
    base = {"a": 1}
    _deep_merge(base, {"a": {"b": 2}})

    assert base == {"a": {"b": 2}}
