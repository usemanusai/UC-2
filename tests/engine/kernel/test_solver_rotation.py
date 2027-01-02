"""Coverage for engine.kernel.solver_rotation.

The rotation policy decides which unpacked extension Chrome loads, so the tests
drive the real state file: selection order, cooldowns, credential gating, the
host-specific preference, and the crash-tolerant load path.
"""

from __future__ import annotations

import json
import os

import pytest

from engine.kernel import solver_rotation as rotation
from engine.kernel.solver_rotation import (
    BY_SLUG,
    SOLVER_CATALOGUE,
    SolverExtension,
    load_state,
    plan_launch_dirs,
    record_outcome,
    reset_rotation,
    save_state,
    select_solver,
    solver_for_dir,
    solver_for_text,
    state_path,
)

pytestmark = pytest.mark.filesystem


@pytest.fixture(autouse=True)
def _no_solver_credentials(monkeypatch):
    """Credential-gated solvers stay out unless a test opts in."""
    for names in rotation.SECRET_ENV.values():
        for name in names:
            monkeypatch.delenv(name, raising=False)


@pytest.fixture()
def project(tmp_path):
    root = tmp_path / "project"
    root.mkdir()
    return str(root)


def read_state(project) -> dict:
    return json.loads(open(state_path(project), encoding="utf-8").read())


# ── Catalogue integrity ─────────────────────────────────────────────────────


def test_catalogue_slugs_and_ids_are_unique():
    slugs = [solver.slug for solver in SOLVER_CATALOGUE]
    # Local unpacked records carry no store ID; only store IDs must be unique.
    ids = [solver.extension_id for solver in SOLVER_CATALOGUE if solver.extension_id]

    assert len(set(slugs)) == len(slugs)
    assert len(set(ids)) == len(ids)
    assert set(BY_SLUG) == set(slugs)


def test_extension_ids_are_well_formed():
    for solver in SOLVER_CATALOGUE:
        if solver.slug in ("rea-extractor", "inpainting-slider"):
            # A local unpacked extension has no store ID; Chrome derives one
            # from the directory path at load time.
            assert solver.extension_id == ""
            continue
        assert len(solver.extension_id) == 32
        assert all("a" <= ch <= "p" for ch in solver.extension_id)


def test_priorities_are_ascending_and_unique():
    priorities = [solver.priority for solver in SOLVER_CATALOGUE]

    assert priorities == sorted(priorities)
    assert len(set(priorities)) == len(priorities)


def test_every_solver_declares_at_least_one_capability():
    for solver in SOLVER_CATALOGUE:
        assert solver.capabilities
        assert all(capability for capability in solver.capabilities)


def test_detection_only_is_derived_from_capabilities():
    detector = BY_SLUG["universal-captcha-detector"]
    solver = BY_SLUG["captcha-helper"]

    assert detector.detection_only is True
    assert solver.detection_only is False


# ── SolverExtension behaviour ──────────────────────────────────────────────


def test_handles_maps_task_kinds_to_capabilities():
    solver = BY_SLUG["captcha-helper"]

    assert solver.handles("image_text") is True
    assert solver.handles("slider") is True
    assert solver.handles("recaptcha") is False
    assert solver.handles("not_a_kind") is False


def test_host_patterns_are_suffix_matched():
    solver = SolverExtension(
        slug="scoped",
        extension_id="b" * 32,
        name="Scoped",
        priority=1,
        fragments=("scoped",),
        capabilities=("image_text",),
        host_patterns=("example.edu",),
    )

    assert solver.matches_host("example.edu") is True
    assert solver.matches_host("EXAMPLE.EDU.") is True
    assert solver.matches_host("sub.example.edu") is True
    assert solver.matches_host("example.com") is False
    assert solver.matches_host(None) is False


def test_solvers_without_patterns_match_every_host():
    assert BY_SLUG["captcha-helper"].matches_host("anything.example") is True
    assert BY_SLUG["captcha-helper"].matches_host(None) is True


def test_wildcard_pattern_matches_every_host():
    solver = SolverExtension(
        slug="wildcard",
        extension_id="a" * 32,
        name="Wildcard",
        priority=1,
        fragments=("wildcard",),
        capabilities=("image_text",),
        host_patterns=("*",),
    )

    assert solver.matches_host("example.com") is True
    assert solver.matches_host("other.example") is True


# ── Text and directory resolution ──────────────────────────────────────────


@pytest.mark.parametrize(
    "text, expected",
    [
        ("Captcha Plugin: Turnstile Solver by Raptor", "raptor-turnstile"),
        ("Captcha Helper", "captcha-helper"),
        ("ijmhjekchmipnifjiahkapifokdffffo", "raptor-turnstile"),
        ("something unrelated", None),
        ("", None),
    ],
)
def test_solver_for_text_matches_fragments_ids_and_names(text, expected):
    solver = solver_for_text(text)

    assert (solver.slug if solver else None) == expected


def test_solver_for_text_joins_multiple_haystacks():
    solver = solver_for_text("random name", "blazcaptcha")

    assert solver is not None
    assert solver.slug == "blazcaptcha"


def test_solver_for_dir_uses_the_directory_name(tmp_path):
    directory = tmp_path / "turnstile-solver"
    directory.mkdir()

    assert solver_for_dir(str(directory)).slug == "raptor-turnstile"


def test_solver_for_dir_reads_the_manifest(tmp_path):
    directory = tmp_path / "extension-1234"
    directory.mkdir()
    (directory / "manifest.json").write_text(
        json.dumps({"name": "Captcha Plugin: Turnstile Solver by Raptor", "description": "solves"}),
        encoding="utf-8",
    )

    assert solver_for_dir(str(directory)).slug == "raptor-turnstile"


def test_solver_for_dir_returns_none_without_a_match(tmp_path):
    directory = tmp_path / "some-other-extension"
    directory.mkdir()
    (directory / "manifest.json").write_text(json.dumps({"name": "Unrelated"}), encoding="utf-8")

    assert solver_for_dir(str(directory)) is None


def test_solver_for_dir_tolerates_a_broken_manifest(tmp_path):
    directory = tmp_path / "broken-extension"
    directory.mkdir()
    (directory / "manifest.json").write_text("{not json", encoding="utf-8")

    assert solver_for_dir(str(directory)) is None


# ── State persistence ──────────────────────────────────────────────────────


def test_missing_state_yields_the_default(project):
    state = load_state(project)

    assert state["version"] == rotation.STATE_VERSION
    assert state["active"] is None
    assert state["cursor"] == 0
    assert state["history"] == []
    assert state["policy"]["cooldown_ms"] == rotation.DEFAULT_COOLDOWN_MS


def test_save_then_load_round_trips(project):
    state = load_state(project)
    state["cursor"] = 3
    save_state(project, state)

    assert load_state(project)["cursor"] == 3


def test_save_rotates_a_backup(project):
    save_state(project, load_state(project))
    state = load_state(project)
    state["cursor"] = 5
    save_state(project, state)

    assert os.path.isfile(state_path(project) + ".bak")


def test_corrupt_state_is_quarantined(project):
    save_state(project, load_state(project))
    with open(state_path(project), "w", encoding="utf-8") as handle:
        handle.write("{broken")

    state = load_state(project)

    assert state["cursor"] == 0
    assert os.path.isfile(os.path.splitext(state_path(project))[0] + ".json.corrupt")


def test_unknown_active_solver_is_dropped(project):
    state = load_state(project)
    state["active"] = "not-a-solver"
    save_state(project, state)

    assert load_state(project)["active"] is None


def test_cursor_is_taken_modulo_the_catalogue_size(project):
    state = load_state(project)
    state["cursor"] = len(SOLVER_CATALOGUE) + 2
    save_state(project, state)

    assert load_state(project)["cursor"] == 2


def test_history_is_truncated_to_the_policy_limit(project):
    state = load_state(project)
    state["policy"]["max_history"] = 5
    state["history"] = [{"at_ms": index, "solver": "captcha-helper", "action": "selected"} for index in range(20)]
    save_state(project, state)

    history = load_state(project)["history"]
    assert len(history) == 5
    assert history[-1]["at_ms"] == 19


def test_non_positive_policy_numbers_keep_the_default(project):
    state = load_state(project)
    state["policy"]["cooldown_ms"] = 0
    save_state(project, state)

    assert load_state(project)["policy"]["cooldown_ms"] == rotation.DEFAULT_COOLDOWN_MS


# ── Selection ──────────────────────────────────────────────────────────────


def test_selection_round_robins_through_the_candidates(project):
    first = select_solver(project, kind="image_text")
    second = select_solver(project, kind="image_text")
    third = select_solver(project, kind="image_text")

    assert len({first.slug, second.slug, third.slug}) == 3


def test_selection_persists_attempt_and_history(project):
    chosen = select_solver(project, kind="image_text", host="example.com", now=1000)

    state = load_state(project)
    stats = state["stats"][chosen.slug]
    assert stats["attempts"] == 1
    assert stats["last_attempt_at_ms"] == 1000
    assert state["history"][-1]["action"] == "selected"
    assert "example.com" in state["history"][-1]["detail"]


def test_advance_false_keeps_the_cursor(project):
    select_solver(project, kind="image_text", advance=True)
    before = load_state(project)["cursor"]
    select_solver(project, kind="image_text", advance=False)

    assert load_state(project)["cursor"] == before


def test_no_candidate_returns_none(project):
    assert select_solver(project, kind="not_a_kind") is None


def test_detection_only_solvers_are_excluded_unless_enabled(project):
    detector = {"universal-captcha-detector"}

    assert select_solver(project, kind="detection", only_slugs=detector) is None

    state = load_state(project)
    state["policy"]["include_detection_only"] = True
    save_state(project, state)

    chosen = select_solver(project, kind="detection", only_slugs=detector)
    assert chosen.slug == "universal-captcha-detector"


def test_credential_gated_solvers_need_their_environment(project, monkeypatch):
    assert select_solver(project, kind="image_text", only_slugs={"auto-captcha-llm"}) is None

    monkeypatch.setenv("UC_AI_API_KEY", "present")
    chosen = select_solver(project, kind="image_text", only_slugs={"auto-captcha-llm"})

    assert chosen.slug == "auto-captcha-llm"


def test_site_login_has_no_catalogue_solver(project):
    assert select_solver(project, kind="site_login") is None
    assert select_solver(project, kind="site_login", host="login.example.edu") is None


def test_rea_extractor_is_local_and_capture_only():
    solver = BY_SLUG["rea-extractor"]

    assert solver.extension_id == ""
    assert solver.requires_credentials is False
    assert "capture" in solver.capabilities
    assert solver.detection_only is False
    assert solver.handles("site_login") is False
    assert solver.handles("recaptcha") is False
    assert solver.matches_host("anything.example") is True


def test_host_specific_solvers_are_preferred(project):
    chosen = select_solver(project, kind="turnstile", host="example.com", only_slugs={"raptor-turnstile"})

    assert chosen.slug == "raptor-turnstile"


def test_a_solver_in_cooldown_is_skipped(project):
    state = load_state(project)
    state["stats"]["captcha-helper"] = {
        "attempts": 1,
        "successes": 0,
        "failures": 1,
        "consecutive_failures": 1,
        "last_attempt_at_ms": 1000,
        "cooldown_until_ms": 10_000,
        "total_latency_ms": 0,
        "last_failure": "timeout",
    }
    save_state(project, state)

    chosen = select_solver(project, kind="image_text", now=5_000, only_slugs={"captcha-helper", "captchax"})

    assert chosen.slug == "captchax"


def test_every_candidate_cooling_still_returns_one(project):
    state = load_state(project)
    for slug in ("captcha-helper", "captchax"):
        state["stats"][slug] = {
            "attempts": 1,
            "successes": 0,
            "failures": 1,
            "consecutive_failures": 1,
            "last_attempt_at_ms": 1000,
            "cooldown_until_ms": 10_000,
            "total_latency_ms": 0,
            "last_failure": "timeout",
        }
    save_state(project, state)

    chosen = select_solver(project, kind="image_text", now=5_000, only_slugs={"captcha-helper", "captchax"})

    assert chosen.slug in {"captcha-helper", "captchax"}


def test_only_slugs_restricts_the_candidate_set(project):
    chosen = select_solver(project, kind="image_text", only_slugs={"blazcaptcha"})

    assert chosen.slug == "blazcaptcha"


# ── Outcomes ───────────────────────────────────────────────────────────────


def test_success_records_latency_and_marks_the_solver_active(project):
    record_outcome(project, "captcha-helper", True, latency_ms=750, now=2000)

    state = load_state(project)
    stats = state["stats"]["captcha-helper"]
    assert stats["successes"] == 1
    assert stats["consecutive_failures"] == 0
    assert stats["total_latency_ms"] == 750
    assert state["active"] == "captcha-helper"
    assert state["history"][-1]["action"] == "succeeded"


def test_failure_sets_a_cooldown_and_clears_the_active_solver(project):
    record_outcome(project, "captcha-helper", False, detail="widget missing", now=2000)

    state = load_state(project)
    stats = state["stats"]["captcha-helper"]
    assert stats["failures"] == 1
    assert stats["consecutive_failures"] == 1
    assert stats["cooldown_until_ms"] == 2000 + rotation.DEFAULT_COOLDOWN_MS
    assert stats["last_failure"] == "widget missing"
    assert state["active"] is None


def test_repeated_failures_back_off_exponentially_up_to_the_cap(project):
    now = 1000
    for _ in range(12):
        record_outcome(project, "captcha-helper", False, now=now)

    stats = load_state(project)["stats"]["captcha-helper"]
    cooldown = stats["cooldown_until_ms"] - now
    assert cooldown == rotation.DEFAULT_MAX_COOLDOWN_MS


def test_success_clears_an_existing_cooldown(project):
    record_outcome(project, "captcha-helper", False, now=1000)
    record_outcome(project, "captcha-helper", True, now=2000)

    stats = load_state(project)["stats"]["captcha-helper"]
    assert stats["cooldown_until_ms"] == 0
    assert stats["consecutive_failures"] == 0


def test_unknown_solver_outcome_is_rejected(project):
    with pytest.raises(ValueError, match="unknown solver"):
        record_outcome(project, "not-a-solver", True)


def test_reset_clears_stats_but_keeps_policy_and_logs_the_reset(project):
    state = load_state(project)
    state["policy"]["max_history"] = 7
    save_state(project, state)
    record_outcome(project, "captcha-helper", True, now=1000)

    fresh = reset_rotation(project, now=5000)

    assert fresh["stats"] == {}
    assert fresh["policy"]["max_history"] == 7
    assert fresh["history"][-1]["action"] == "reset"
    assert load_state(project)["stats"] == {}


# ── Launch planning ────────────────────────────────────────────────────────


def make_extension(root, name):
    directory = root / name
    directory.mkdir(parents=True)
    (directory / "manifest.json").write_text(json.dumps({"name": name}), encoding="utf-8")
    return str(directory)


def test_plan_keeps_one_solver_and_every_other_extension(project, tmp_path):
    import pathlib

    root = pathlib.Path(tmp_path) / "ext"
    other = make_extension(root, "unrelated-tool")
    helper = make_extension(root, "captcha-helper")
    captchax = make_extension(root, "captchax-dir")

    kept, excluded, active = plan_launch_dirs(project, [other, helper, captchax])

    assert other in kept
    assert len([path for path in kept if path != other]) == 1
    assert len(excluded) == 1
    assert active in {"captcha-helper", "captchax"}


def test_plan_without_solvers_keeps_everything(project, tmp_path):
    import pathlib

    root = pathlib.Path(tmp_path) / "ext"
    other = make_extension(root, "unrelated-tool")

    kept, excluded, active = plan_launch_dirs(project, [other])

    assert kept == [other]
    assert excluded == []
    assert active is None


def test_plan_honours_an_explicit_active_slug(project, tmp_path):
    import pathlib

    root = pathlib.Path(tmp_path) / "ext"
    helper = make_extension(root, "captcha-helper")
    captchax = make_extension(root, "captchax-dir")

    kept, excluded, active = plan_launch_dirs(
        project, [helper, captchax], active_slug="captchax"
    )

    assert active == "captchax"
    assert kept == [captchax]
    assert excluded == [helper]


def test_plan_falls_back_to_the_highest_priority_solver(project, tmp_path):
    import pathlib

    root = pathlib.Path(tmp_path) / "ext"
    helper = make_extension(root, "captcha-helper")

    kept, excluded, active = plan_launch_dirs(project, [helper], kind="not_a_kind")

    assert active == "captcha-helper"
    assert kept == [helper]
    assert excluded == []
