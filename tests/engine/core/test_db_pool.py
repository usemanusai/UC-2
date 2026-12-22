"""Coverage for engine.core.db_pool.

Two layers are exercised for real against SQLite on disk:

* :class:`DatabasePool` — the aiosqlite pool used by async callers, including
  checkout/return, rollback on error, exhaustion, and pragma application;
* the module-level synchronous shim (``init_pool``/``is_pool_ready``/``get_pool``)
  that ``validator_pro_v2`` bootstraps through.
"""

from __future__ import annotations

import asyncio
import sqlite3
import sys

import pytest

from engine.core import db_pool
from engine.core.db_pool import DatabasePool, get_pool, init_pool, is_pool_ready

pytestmark = pytest.mark.filesystem


@pytest.fixture(autouse=True)
def _reset_module_singleton():
    """The shim keeps process-global state; never let it leak between tests."""
    original = db_pool._pool_instance
    original_path = db_pool._pool_db_path
    yield
    if db_pool._pool_instance is not None and db_pool._pool_instance is not original:
        db_pool._pool_instance.close()
    db_pool._pool_instance = original
    db_pool._pool_db_path = original_path


def run(coroutine):
    return asyncio.run(coroutine)


# ── Async pool lifecycle ─────────────────────────────────────────────────────


def test_initialize_creates_the_database_file_and_fills_the_pool(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "nested" / "accounts.db"), pool_size=3)
        await pool.initialize()
        try:
            assert (tmp_path / "nested" / "accounts.db").exists()
            assert pool._queue.qsize() == 3
            assert pool._initialized is True
        finally:
            await pool.close()

    run(scenario())


def test_initialize_is_idempotent(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "accounts.db"), pool_size=2)
        await pool.initialize()
        await pool.initialize()
        try:
            assert pool._queue.qsize() == 2
        finally:
            await pool.close()

    run(scenario())


def test_default_pragmas_are_applied_to_every_connection(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "pragmas.db"), pool_size=2)
        await pool.initialize()
        try:
            modes = set()
            foreign_keys = set()
            for _ in range(2):
                async with pool.acquire() as conn:
                    cursor = await conn.execute("PRAGMA journal_mode")
                    modes.add((await cursor.fetchone())[0].lower())
                    cursor = await conn.execute("PRAGMA foreign_keys")
                    foreign_keys.add((await cursor.fetchone())[0])
            assert modes == {"wal"}
            assert foreign_keys == {1}
        finally:
            await pool.close()

    run(scenario())


def test_caller_pragmas_override_the_defaults(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "override.db"), pool_size=1, pragmas={"synchronous": "FULL"})
        assert pool.pragmas["synchronous"] == "FULL"
        assert pool.pragmas["journal_mode"] == "WAL"
        await pool.initialize()
        try:
            async with pool.acquire() as conn:
                cursor = await conn.execute("PRAGMA synchronous")
                assert (await cursor.fetchone())[0] == 2
        finally:
            await pool.close()

    run(scenario())


def test_close_drains_the_queue_and_allows_reinitialisation(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "closed.db"), pool_size=2)
        await pool.initialize()
        await pool.close()

        assert pool._queue.empty()
        assert pool._initialized is False

        await pool.initialize()
        try:
            assert pool._queue.qsize() == 2
        finally:
            await pool.close()

    run(scenario())


# ── Checkout semantics ───────────────────────────────────────────────────────


def test_acquire_without_initialize_lazily_initialises(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "lazy.db"), pool_size=1)
        async with pool.acquire() as conn:
            cursor = await conn.execute("SELECT 1")
            assert (await cursor.fetchone())[0] == 1
        assert pool._initialized is True
        await pool.close()

    run(scenario())


def test_acquire_returns_the_connection_to_the_pool(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "return.db"), pool_size=1)
        await pool.initialize()
        try:
            async with pool.acquire() as first:
                assert pool._queue.qsize() == 0
                conn_id = id(first)
            # The single pooled connection is handed back, so the next checkout
            # must observe the same object rather than a fresh one.
            assert pool._queue.qsize() == 1
            async with pool.acquire() as second:
                assert id(second) == conn_id
            assert pool._queue.qsize() == 1
        finally:
            await pool.close()

    run(scenario())


def test_exception_inside_acquire_rolls_back_and_returns_the_connection(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "rollback.db"), pool_size=1)
        await pool.initialize()
        try:
            async with pool.acquire() as conn:
                await conn.execute("CREATE TABLE t (value INTEGER)")
                await conn.execute("INSERT INTO t VALUES (1)")
                # The pool hands the connection back uncommitted on a clean exit;
                # durability is the caller's decision.
                await conn.commit()

            with pytest.raises(RuntimeError, match="boom"):
                async with pool.acquire() as conn:
                    await conn.execute("INSERT INTO t VALUES (2)")
                    raise RuntimeError("boom")

            assert pool._queue.qsize() == 1
            rows = await pool.execute("SELECT value FROM t ORDER BY value")
            assert rows == [{"value": 1}]
        finally:
            await pool.close()

    run(scenario())


def test_pool_exhaustion_blocks_until_a_connection_returns(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "exhaust.db"), pool_size=1)
        await pool.initialize()
        try:
            checkout = pool.acquire()
            conn = await checkout.__aenter__()
            assert pool._queue.qsize() == 0

            # A second checkout has nothing to hand out, so it parks on the queue
            # rather than opening an extra connection behind the pool's back.
            with pytest.raises(asyncio.TimeoutError):
                await asyncio.wait_for(pool.acquire().__aenter__(), timeout=0.2)

            await checkout.__aexit__(None, None, None)
            assert pool._queue.qsize() == 1
            async with pool.acquire() as second:
                assert id(second) == id(conn)
        finally:
            await pool.close()

    run(scenario())


# ── Convenience helpers ──────────────────────────────────────────────────────


def test_execute_returns_rows_as_dicts_and_commits(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "execute.db"), pool_size=1)
        await pool.initialize()
        try:
            await pool.execute("CREATE TABLE accounts (email TEXT, verdict TEXT)")
            await pool.executemany(
                "INSERT INTO accounts (email, verdict) VALUES (?, ?)",
                [("a@example.com", "valid"), ("b@example.com", "invalid")],
            )
            rows = await pool.execute("SELECT email, verdict FROM accounts ORDER BY email")
            assert rows == [
                {"email": "a@example.com", "verdict": "valid"},
                {"email": "b@example.com", "verdict": "invalid"},
            ]
        finally:
            await pool.close()

    run(scenario())


def test_execute_surfaces_sql_errors(tmp_path):
    async def scenario():
        pool = DatabasePool(str(tmp_path / "bad-sql.db"), pool_size=1)
        await pool.initialize()
        try:
            with pytest.raises(sqlite3.OperationalError):
                await pool.execute("SELECT * FROM missing_table")
        finally:
            await pool.close()

    run(scenario())


def test_missing_aiosqlite_reports_the_install_hint(tmp_path, monkeypatch):
    monkeypatch.setitem(sys.modules, "aiosqlite", None)
    pool = DatabasePool(str(tmp_path / "no-driver.db"), pool_size=1)

    with pytest.raises(ImportError, match="pip install aiosqlite"):
        run(pool.initialize())


# ── Synchronous shim ─────────────────────────────────────────────────────────


def test_sync_shim_bootstraps_and_serves_a_live_connection(tmp_path):
    db_path = str(tmp_path / "shim" / "checked.db")
    assert is_pool_ready() is False

    init_pool(db_path)

    assert is_pool_ready() is True
    assert get_pool().db_path == db_path
    conn = get_pool().connect()
    conn.execute("CREATE TABLE verdicts (email TEXT)")
    conn.execute("INSERT INTO verdicts VALUES ('a@example.com')")
    conn.commit()
    assert conn.execute("SELECT email FROM verdicts").fetchone()[0] == "a@example.com"

    journal = conn.execute("PRAGMA journal_mode").fetchone()[0].lower()
    assert journal == "wal"
    assert conn.execute("PRAGMA foreign_keys").fetchone()[0] == 1


def test_sync_shim_reports_missing_initialisation(tmp_path):
    db_pool._pool_instance = None

    with pytest.raises(RuntimeError, match="has not been initialised"):
        get_pool()

    init_pool(str(tmp_path / "after.db"))
    assert get_pool().db_path == str(tmp_path / "after.db")


def test_sync_shim_close_is_idempotent(tmp_path):
    init_pool(str(tmp_path / "closeme.db"))
    pool = get_pool()
    pool.close()
    pool.close()  # second close must not raise


def test_sync_shim_creates_the_parent_directory(tmp_path):
    db_path = tmp_path / "deep" / "tree" / "db.sqlite"
    init_pool(str(db_path))

    assert db_path.exists()
    assert is_pool_ready() is True
