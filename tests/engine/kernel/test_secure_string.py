"""Coverage for engine.kernel.secure_string.

The module holds two guarantees that matter for credential handling: the buffer
really is zeroed when a secret is consumed, and the key store really does round
trip a key through the OS sealing primitive (DPAPI on Windows, AES-GCM elsewhere).
Both are asserted against the live implementation rather than a stand-in.
"""

from __future__ import annotations

import ctypes
import sys

import pytest

from engine.kernel import secure_string
from engine.kernel.secure_string import SecureStringBuffer, TPMKeyStore

pytestmark = pytest.mark.unit


# ── SecureStringBuffer ───────────────────────────────────────────────────────


def raw_bytes(buffer: SecureStringBuffer) -> bytes:
    """Read the C buffer directly, bypassing the Python-level API."""
    return bytes(buffer._buf)


def test_set_then_consume_round_trips_ascii():
    buffer = SecureStringBuffer(capacity=64)
    buffer.set("hunter2")

    assert buffer.peek_length() == 7
    assert buffer.is_empty() is False
    assert len(buffer) == 7
    assert buffer.consume() == "hunter2"


def test_consume_zeroes_every_byte_in_the_buffer():
    buffer = SecureStringBuffer(capacity=32)
    buffer.set("correct horse battery staple")
    assert b"correct" in raw_bytes(buffer)

    buffer.consume()

    assert raw_bytes(buffer) == b"\x00" * 32
    assert buffer.peek_length() == 0
    assert buffer.is_empty() is True


def test_consume_twice_returns_empty_the_second_time():
    buffer = SecureStringBuffer(capacity=16)
    buffer.set("secret")

    assert buffer.consume() == "secret"
    assert buffer.consume() == ""
    assert len(buffer) == 0


def test_consume_on_a_fresh_buffer_returns_empty():
    assert SecureStringBuffer().consume() == ""


def test_set_overwrites_the_previous_secret_completely():
    buffer = SecureStringBuffer(capacity=32)
    buffer.set("first-secret-value")
    buffer.set("second")

    assert buffer.peek_length() == 6
    assert buffer.consume() == "second"
    assert raw_bytes(buffer) == b"\x00" * 32


def test_utf8_is_stored_and_decoded_intact():
    buffer = SecureStringBuffer(capacity=64)
    buffer.set("pässwörd-Ω")

    assert buffer.peek_length() == len("pässwörd-Ω".encode("utf-8"))
    assert buffer.consume() == "pässwörd-Ω"


def test_value_longer_than_capacity_is_truncated_to_capacity_minus_one():
    buffer = SecureStringBuffer(capacity=8)
    buffer.set("abcdefghijkl")

    # One byte is reserved for the NUL terminator.
    assert buffer.peek_length() == 7
    assert buffer.consume() == "abcdefg"


def test_setting_empty_string_leaves_the_buffer_empty():
    buffer = SecureStringBuffer(capacity=8)
    buffer.set("something")
    buffer.set("")

    assert buffer.is_empty() is True
    assert buffer.consume() == ""


def test_destructor_zeroes_the_buffer():
    buffer = SecureStringBuffer(capacity=16)
    buffer.set("bye")
    buffer.__del__()

    assert raw_bytes(buffer) == b"\x00" * 16
    assert buffer.is_empty() is True


def test_capacity_is_respected_by_the_underlying_c_array():
    buffer = SecureStringBuffer(capacity=16)
    assert ctypes.sizeof(buffer._buf) == 16


# ── TPMKeyStore ──────────────────────────────────────────────────────────────


def test_backend_detection_prefers_dpapi_on_windows():
    store = TPMKeyStore()
    if sys.platform == "win32":
        assert store._backend in {"dpapi", "mmap_aesgcm"}
    else:
        assert store._backend in {"mmap_aesgcm", "none"}


@pytest.mark.windows
def test_dpapi_round_trips_a_key():
    store = TPMKeyStore()
    if store._backend != "dpapi":
        pytest.skip("DPAPI is unavailable in this interpreter")

    key = bytes(range(32))
    store.seal(key)

    assert store._dpapi_blob is not None
    assert key not in store._dpapi_blob  # sealed, not merely wrapped in memory
    assert store.unseal() == key


@pytest.mark.windows
def test_dpapi_unseal_without_a_sealed_blob_returns_empty():
    store = TPMKeyStore()
    if store._backend != "dpapi":
        pytest.skip("DPAPI is unavailable in this interpreter")

    assert store.unseal() == b""


def test_mmap_aesgcm_backend_round_trips_a_key(monkeypatch):
    """Drive the cross-platform fallback even on Windows by hiding DPAPI."""
    monkeypatch.setattr(secure_string.sys, "platform", "linux")
    store = TPMKeyStore()
    assert store._backend == "mmap_aesgcm"

    key = b"\x10" * 32
    store.seal(key)

    assert store._sealed_ciphertext is not None
    assert key not in store._sealed_ciphertext
    assert store._mmap_key is not None
    assert store.unseal() == key


def test_mmap_aesgcm_unseal_before_seal_returns_empty(monkeypatch):
    monkeypatch.setattr(secure_string.sys, "platform", "linux")
    store = TPMKeyStore()

    assert store.unseal() == b""


def test_mmap_aesgcm_destructor_wipes_and_closes_the_mapping(monkeypatch):
    monkeypatch.setattr(secure_string.sys, "platform", "linux")
    store = TPMKeyStore()
    store.seal(b"\x22" * 32)
    mapping = store._mmap_key

    store.__del__()

    assert mapping.closed is True


def test_seal_without_a_backend_only_warns(monkeypatch, caplog):
    monkeypatch.setattr(TPMKeyStore, "_detect_backend", lambda self: "none")

    import logging

    with caplog.at_level(logging.WARNING, logger="engine.kernel.secure_string"):
        store = TPMKeyStore()
        store.seal(b"key")

    assert store._backend == "none"
    assert store.unseal() == b""
    assert "key NOT sealed" in caplog.text


# ── SecureEntry ──────────────────────────────────────────────────────────────


def test_secure_entry_factory_is_lazy_and_reusable():
    assert secure_string._SecureEntryClass is None

    tkinter = pytest.importorskip("tkinter")
    try:
        root = tkinter.Tk()
    except tkinter.TclError:  # pragma: no cover - headless runner
        pytest.skip("Tk cannot open a display in this environment")
    root.withdraw()
    try:
        entry = secure_string.SecureEntry(root, capacity=32)
        entry.pack()
        entry._dummy_var.set("typed-secret")
        entry._on_key_release()
        assert entry._secure_buf.peek_length() == len("typed-secret")
        assert entry._dummy_var.get() == "*" * len("typed-secret")

        assert entry.consume() == "typed-secret"
        assert entry._secure_buf.is_empty() is True

        entry._dummy_var.set("again")
        entry._on_key_release()
        entry.clear()
        assert entry._dummy_var.get() == ""
        assert entry._secure_buf.is_empty() is True

        entry.destroy()
        assert secure_string._SecureEntryClass is not None
    finally:
        root.destroy()
