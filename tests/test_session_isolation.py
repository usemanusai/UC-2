"""Coverage for session_isolation.

Every case runs against a real SQLite registry and real profile directories in a
sandbox, so port allocation, encrypted registry rows, profile seeding, and stale
purging are verified as they behave on disk.
"""

from __future__ import annotations

import json
import os
import socket
import sqlite3
import time

import pytest

import session_isolation
from session_isolation import SessionIsolationManager

pytestmark = pytest.mark.filesystem


@pytest.fixture()
def manager(tmp_path):
    return SessionIsolationManager(base_temp_dir=str(tmp_path / "sessions"))



def read_prefs(data_dir, profile="Default"):
    import pathlib

    return json.loads((pathlib.Path(data_dir) / profile / "Preferences").read_text(encoding="utf-8"))

def read_registry(registry: SessionIsolationManager) -> list:
    conn = sqlite3.connect(os.path.join(registry.base_temp_dir, "sessions_registry.db"))
    try:
        return conn.execute("SELECT key, port, data_dir, clock_json, last_node FROM state_registry").fetchall()
    finally:
        conn.close()


# ── Construction and schema ─────────────────────────────────────────────────


def test_manager_creates_the_base_directory_and_registry(tmp_path):
    manager = SessionIsolationManager(str(tmp_path / "nested" / "sessions"))

    assert os.path.isdir(manager.base_temp_dir)
    assert os.path.isfile(os.path.join(manager.base_temp_dir, "sessions_registry.db"))
    conn = sqlite3.connect(os.path.join(manager.base_temp_dir, "sessions_registry.db"))
    columns = {row[1] for row in conn.execute("PRAGMA table_info(state_registry)")}
    conn.close()
    assert columns == {"key", "port", "data_dir", "clock_json", "last_node", "updated_at"}


# ── Session lifecycle ───────────────────────────────────────────────────────


def test_create_session_allocates_a_port_and_directory(manager):
    port, data_dir = manager.create_session("account-1")

    assert 15000 <= port <= 25000
    assert os.path.isdir(data_dir)
    assert os.path.basename(data_dir) == "session_account-1"


def test_create_session_registers_an_encrypted_row(manager):
    port, data_dir = manager.create_session("account-1")

    rows = read_registry(manager)
    assert len(rows) == 1
    key, stored_port, stored_dir, clock_json, node = rows[0]
    assert key == "account-1"
    assert stored_port == port
    # The directory and the vector clock are sealed at rest.
    assert stored_dir != data_dir
    assert "session_account-1" not in stored_dir
    assert "node_" in node or node.startswith("node_")
    assert clock_json


def test_second_session_gets_a_different_port(manager):
    first_port, first_dir = manager.create_session("a")
    second_port, second_dir = manager.create_session("b")

    assert first_port != second_port
    assert first_dir != second_dir
    assert len(read_registry(manager)) == 2


def test_creating_the_same_session_again_reuses_the_key_and_clears_the_directory(manager):
    _port, data_dir = manager.create_session("repeat")
    marker = os.path.join(data_dir, "stale.txt")
    with open(marker, "w", encoding="utf-8") as handle:
        handle.write("old")

    _port2, data_dir2 = manager.create_session("repeat")

    assert data_dir2 == data_dir
    assert not os.path.exists(marker)
    assert len(read_registry(manager)) == 1


def test_cleanup_session_removes_the_directory_and_row(manager):
    _port, data_dir = manager.create_session("gone")

    manager.cleanup_session("gone")

    assert not os.path.exists(data_dir)
    assert read_registry(manager) == []


def test_cleanup_of_an_unknown_session_is_silent(manager):
    manager.cleanup_session("never-created")

    assert read_registry(manager) == []


def test_purge_all_clears_registry_and_directories_but_keeps_the_database(manager):
    _port, data_dir = manager.create_session("one")
    manager.create_session("two")

    manager.purge_all()

    assert not os.path.exists(data_dir)
    assert read_registry(manager) == []
    assert os.path.isfile(os.path.join(manager.base_temp_dir, "sessions_registry.db"))


def test_purge_stale_sessions_removes_old_directories_only(manager):
    _port, old_dir = manager.create_session("old")
    _port2, fresh_dir = manager.create_session("fresh")
    stale_time = time.time() - 7200
    for path in (old_dir, os.path.join(manager.base_temp_dir, "orphan_dir")):
        if path == old_dir:
            os.utime(path, (stale_time, stale_time))
    os.makedirs(os.path.join(manager.base_temp_dir, "orphan_dir"), exist_ok=True)
    os.utime(os.path.join(manager.base_temp_dir, "orphan_dir"), (stale_time, stale_time))

    manager.purge_stale_sessions(max_age_seconds=3600)

    assert not os.path.exists(old_dir)
    assert not os.path.exists(os.path.join(manager.base_temp_dir, "orphan_dir"))
    assert os.path.isdir(fresh_dir)


def test_purge_stale_sessions_on_a_missing_directory_is_a_noop(tmp_path):
    manager = SessionIsolationManager(str(tmp_path / "sessions"))
    import shutil

    shutil.rmtree(manager.base_temp_dir)

    manager.purge_stale_sessions()  # must not raise


# ── Identity gate ───────────────────────────────────────────────────────────


@pytest.mark.parametrize("action", ["create", "cleanup", "purge"])
def test_identity_failure_blocks_the_operation(monkeypatch, manager, action):
    from engine.kernel.math_engine import crypto

    monkeypatch.setattr(crypto, "verify_identity_integrity", lambda: False)

    with pytest.raises(PermissionError, match="Hardware fingerprint mismatch"):
        if action == "create":
            manager.create_session("x")
        elif action == "cleanup":
            manager.cleanup_session("x")
        else:
            manager.purge_all()


# ── Port allocation ─────────────────────────────────────────────────────────


def test_free_port_avoids_occupied_ports(monkeypatch, manager):
    monkeypatch.setattr(session_isolation.random, "randint", lambda low, high: 15001)

    assert manager._find_free_port_safe({15001, 15002}) == 9222  # exhausts the 100 tries
    assert manager._find_free_port_safe(set()) == 15001


def test_free_port_skips_a_locally_bound_port(manager):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as held:
        held.bind(("127.0.0.1", 0))
        held.listen(1)
        bound_port = held.getsockname()[1]

        port = manager._find_free_port_safe({bound_port})

    assert port != bound_port


# ── Isolated session helper ────────────────────────────────────────────────


def test_isolated_session_hashes_the_account_identifier(manager, tmp_path):
    session = manager.get_isolated_session("user@example.com", project_root=str(tmp_path))

    assert set(session) == {"port", "dir", "ext_arg"}
    assert session["ext_arg"] is None
    import hashlib

    expected_id = hashlib.md5(b"user@example.com").hexdigest()[:12]
    assert session["dir"].endswith(f"session_{expected_id}")


def test_isolated_session_does_not_reuse_the_raw_identifier(manager, tmp_path):
    session = manager.get_isolated_session("plain-text@example.com", project_root=str(tmp_path))

    assert "plain-text" not in session["dir"]
    assert "@" not in session["dir"]


def test_isolated_session_loads_extensions_when_present(manager, tmp_path):
    ext_dir = tmp_path / "_ext_unpacked" / "solver"
    ext_dir.mkdir(parents=True)
    (ext_dir / "manifest.json").write_text(
        json.dumps({"name": "Solver", "version": "1.2.3", "permissions": ["storage"], "host_permissions": []}),
        encoding="utf-8",
    )

    session = manager.get_isolated_session("acc", load_extensions=True, project_root=str(tmp_path))

    assert session["ext_arg"] == f"--load-extension={ext_dir}"
    prefs_path = os.path.join(session["dir"], "Profile 1", "Preferences")
    assert os.path.isfile(prefs_path)
    prefs = read_prefs(session["dir"], "Profile 1")
    assert prefs["extensions"]["ui"]["developer_mode"] is True
    # The unpacked extension id is pinned to the toolbar; Chrome populates
    # extensions.settings itself (Preferences Protection), so that map stays empty.
    assert len(prefs["extensions"]["toolbar"]) == 1
    assert prefs["browser"]["has_seen_welcome_page"] is True
    assert prefs["profile"]["exited_cleanly"] is True


def test_profile_seeding_defaults_to_the_default_profile(manager, tmp_path):
    data_dir = str(tmp_path / "session_x")
    os.makedirs(data_dir)

    manager.seed_profile_for_extensions(data_dir, profile_directory="")

    assert os.path.isfile(os.path.join(data_dir, "Default", "Preferences"))


def test_extension_id_derivation_is_deterministic(manager, tmp_path):
    ext_dir = tmp_path / "_ext_unpacked" / "ext-a"
    ext_dir.mkdir(parents=True)
    (ext_dir / "manifest.json").write_text(json.dumps({"name": "A"}), encoding="utf-8")

    manager.seed_profile_for_extensions(str(tmp_path / "p1"), profile_directory="Default", ext_dirs=[str(ext_dir)])
    manager.seed_profile_for_extensions(str(tmp_path / "p2"), profile_directory="Default", ext_dirs=[str(ext_dir)])

    ids_first = read_prefs(tmp_path / "p1")["extensions"]["toolbar"]
    ids_second = read_prefs(tmp_path / "p2")["extensions"]["toolbar"]
    assert ids_first == ids_second
    assert len(ids_first) == 1
    derived = ids_first[0]
    assert len(derived) == 32
    assert all("a" <= ch <= "p" for ch in derived)


def test_profile_seeding_skips_extensions_without_a_manifest(manager, tmp_path):
    empty = tmp_path / "empty-ext"
    empty.mkdir()

    manager.seed_profile_for_extensions(str(tmp_path / "profile"), profile_directory="Default", ext_dirs=[str(empty)])

    prefs = read_prefs(tmp_path / "profile")
    # No manifest means no extension id, so nothing is pinned at all.
    assert prefs["extensions"].get("toolbar", []) == []
    assert prefs["extensions"]["ui"]["developer_mode"] is True


# ── Extension discovery ────────────────────────────────────────────────────


def test_collect_finds_extensions_in_both_roots(manager, tmp_path):
    for root in ("_ext_unpacked", "chrome_extensions"):
        ext_dir = tmp_path / root / f"{root}-solver"
        ext_dir.mkdir(parents=True)
        (ext_dir / "manifest.json").write_text(json.dumps({"name": root}), encoding="utf-8")

    found = manager._collect_all_ext_dirs(str(tmp_path))

    assert len(found) == 2
    assert all(os.path.isfile(os.path.join(path, "manifest.json")) for path in found)


def test_collect_ignores_directories_without_manifests(manager, tmp_path):
    (tmp_path / "_ext_unpacked" / "not-an-extension").mkdir(parents=True)

    assert manager._collect_all_ext_dirs(str(tmp_path)) == []


def test_collect_on_a_project_without_extensions_returns_empty(manager, tmp_path):
    assert manager._collect_all_ext_dirs(str(tmp_path)) == []


def test_extension_load_argument_is_none_without_extensions(manager, tmp_path):
    assert manager.get_extension_load_arg(str(tmp_path)) is None


def test_extension_load_argument_lists_every_valid_directory(manager, tmp_path):
    ext_dir = tmp_path / "_ext_unpacked" / "solver"
    ext_dir.mkdir(parents=True)
    (ext_dir / "manifest.json").write_text(json.dumps({"name": "Solver"}), encoding="utf-8")

    argument = manager.get_extension_load_arg(str(tmp_path))

    assert argument == f"--load-extension={ext_dir}"
