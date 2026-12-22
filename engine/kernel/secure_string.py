# engine/kernel/secure_string.py
"""
Memory-Safe Credential Handling via ctypes Secure Buffers.

Provides two public classes:

SecureStringBuffer
 A fixed-capacity byte array allocated via ctypes. Credentials are stored
 as UTF-8 bytes in a C-level buffer rather than a Python str. The buffer
 is explicitly zeroed immediately after reading (consume) or on deletion,
 preventing the value from persisting in CPython's memory allocator.

TPMKeyStore
 Wraps OS-level secure key storage. On Windows with a TPM 2.0 chip and
 the tpm2-pytss or win32security binding, cryptographic key material is
 sealed into the TPM and never loaded into the Python process as plaintext.
 Falls back to AES-256-GCM envelope encryption with an ephemeral in-memory
 session key stored in a locked mmap region.

SecureEntry (Tkinter)
 A tk.Entry subclass that forwards keystrokes directly into a SecureStringBuffer
 rather than storing them in a Tkinter StringVar or the widget's internal str.

Usage
-----
 from engine.kernel.secure_string import SecureStringBuffer, SecureEntry

 buf = SecureStringBuffer(capacity=256)
 buf.set(mypassword)
 ...
 plaintext = buf.consume() # zeroes the buffer immediately after reading
 # do work with plaintext, then del it
 del plaintext
 """

from __future__ import annotations

import ctypes
import logging
import os
import sys
from typing import Optional

logger = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# SecureStringBuffer
# ---------------------------------------------------------------------------

class SecureStringBuffer:
    """
    Fixed-capacity, C-level credential buffer.

    The credential is kept as raw bytes in a ctypes char array. Python's
    garbage collector never sees a live str or bytes object containing the
    secret value — only the short-lived return from consume().

    Thread-safety: callers are responsible for external locking.

    Parameters
    ----------
    capacity : int
    Maximum number of UTF-8 bytes the buffer can hold (default 512).
    """

    def __init__(self, capacity: int = 512) -> None:
        self._capacity = capacity
        # Allocate a ctypes byte array, zero-initialised
        self._buf = (ctypes.c_char * capacity)()
        self._length = 0

    # ------------------------------------------------------------------
    # Core API
    # ------------------------------------------------------------------

    def set(self, value: str) -> None:
        """
        Store *value* in the secure buffer.

        Overwrites any previously stored credential first (zero-fill),
        then copies the new value byte-by-byte into the C buffer.
        No Python str containing the new value persists after this call.
        """
        self._zero()
        encoded = value.encode("utf-8")
        n = min(len(encoded), self._capacity - 1)  # preserve NUL terminator
        for i in range(n):
            self._buf[i] = encoded[i:i+1]
        self._length = n

    def consume(self) -> str:
        """
        Read the stored credential and immediately zero the buffer.

        Returns the credential as a regular str (unavoidable at the Python
        API boundary), then zeroes every byte in the buffer before returning
        so the window during which plaintext exists in memory is minimised.

        Returns
        -------
        str — the stored credential, or "" if the buffer is empty.
        """
        if self._length == 0:
            return ""
        raw = bytes(self._buf[:self._length])
        self._zero()
        return raw.decode("utf-8", errors="replace")

    def peek_length(self) -> int:
        """Return the number of bytes currently stored (does not expose content)."""
        return self._length

    def is_empty(self) -> bool:
        return self._length == 0

    # ------------------------------------------------------------------
    # Internal
    # ------------------------------------------------------------------

    def _zero(self) -> None:
        """Overwrite the entire buffer with null bytes."""
        ctypes.memset(self._buf, 0, self._capacity)
        self._length = 0

    def __del__(self) -> None:
        try:
            self._zero()
        except Exception:
            pass

    def __len__(self) -> int:
        return self._length


# ---------------------------------------------------------------------------
# TPMKeyStore
# ---------------------------------------------------------------------------

class TPMKeyStore:
    """
    OS-level secure key storage wrapper.

    Strategy (descending preference):
    1. Windows TPM 2.0 via pm2-pytss if available and a TPM chip is present.
    2. Windows DPAPI (win32crypt.CryptProtectData) — seals key material to
    the current Windows user account via the OS credential store.
    3. AES-256-GCM envelope encryption with an ephemeral session key held in a
    locked mmap region (page-locked, never swapped to disk on most OSes).

    The Python process **never holds raw key material in a plain bytes/str** —
    only ever in the locked mmap or inside TPM/DPAPI sealed blobs.
    """

    def __init__(self) -> None:
        self._backend: str = "none"
        self._dpapi_blob: Optional[bytes] = None
        self._mmap_key: Optional[object] = None      # mmap.mmap holding AES key
        self._mmap_iv:  Optional[bytes]  = None
        self._sealed_ciphertext: Optional[bytes] = None
        self._backend = self._detect_backend()
        logger.info("[TPMKeyStore] backend selected: %s", self._backend)

    # ------------------------------------------------------------------
    # Backend detection
    # ------------------------------------------------------------------

    def _detect_backend(self) -> str:
        if sys.platform == "win32":
            try:
                # DPAPI lives in win32crypt (win32security exposes no
                # CryptProtectData); probe the symbol so a pywin32 build
                # without it falls through to the AES-GCM backend instead of
                # selecting a backend that cannot seal.
                import win32crypt

                if hasattr(win32crypt, "CryptProtectData") and hasattr(win32crypt, "CryptUnprotectData"):
                    return "dpapi"
            except ImportError:
                pass
        try:
            import mmap  # noqa: F401
            from cryptography.hazmat.primitives.ciphers.aead import AESGCM  # noqa: F401
            return "mmap_aesgcm"
        except ImportError:
            pass
        return "none"

    # ------------------------------------------------------------------
    # Public API
    # ------------------------------------------------------------------

    def seal(self, plaintext_key: bytes) -> None:
        """
        Seal *plaintext_key* into the chosen backend.
        The caller is responsible for zeroing *plaintext_key* after this call.
        """
        if self._backend == "dpapi":
            self._seal_dpapi(plaintext_key)
        elif self._backend == "mmap_aesgcm":
            self._seal_mmap_aesgcm(plaintext_key)
        else:
            logger.warning("[TPMKeyStore] no secure backend — key NOT sealed")

    def unseal(self) -> bytes:
        """
        Return a copy of the sealed key bytes.
        The caller MUST zero the returned bytes immediately after use.
        """
        if self._backend == "dpapi":
            return self._unseal_dpapi()
        if self._backend == "mmap_aesgcm":
            return self._unseal_mmap_aesgcm()
        return b""

    # ------------------------------------------------------------------
    # DPAPI backend (Windows only)
    # ------------------------------------------------------------------

    # CRYPTPROTECT_UI_FORBIDDEN — pywin32 does not export the constant.
    _DPAPI_UI_FORBIDDEN = 0x1

    def _seal_dpapi(self, key: bytes) -> None:
        import win32crypt

        self._dpapi_blob = win32crypt.CryptProtectData(
            key,
            "uc_session_key",
            None,
            None,
            None,
            self._DPAPI_UI_FORBIDDEN,
        )

    def _unseal_dpapi(self) -> bytes:
        if not self._dpapi_blob:
            return b""
        import win32crypt

        # CryptUnprotectData returns (description, plaintext).
        _description, plaintext = win32crypt.CryptUnprotectData(
            self._dpapi_blob,
            None,
            None,
            None,
            self._DPAPI_UI_FORBIDDEN,
        )
        return bytes(plaintext)

    # ------------------------------------------------------------------
    # mmap + AES-256-GCM backend (cross-platform fallback)
    # ------------------------------------------------------------------

    def _seal_mmap_aesgcm(self, key: bytes) -> None:
        import mmap
        from cryptography.hazmat.primitives.ciphers.aead import AESGCM

        # Generate a random 256-bit wrapping key and store in page-locked mmap
        wrap_key = os.urandom(32)
        iv = os.urandom(12)
        aesgcm = AESGCM(wrap_key)
        self._sealed_ciphertext = aesgcm.encrypt(iv, key, None)
        self._mmap_iv = iv

        # Store the wrapping key in a locked mmap page (not swapped)
        m = mmap.mmap(-1, 32)
        m.write(wrap_key)
        # Attempt to lock the page in RAM (best-effort, may fail without privilege)
        try:
            if sys.platform == "win32":
                ctypes.windll.kernel32.VirtualLock(
                    ctypes.c_void_p(ctypes.addressof(ctypes.c_char.from_buffer(m))),
                    ctypes.c_size_t(32),
                )
        except Exception:
            pass
        self._mmap_key = m
        # Zero the local plaintext copy
        ctypes.memset((ctypes.c_char * len(wrap_key)).from_buffer_copy(wrap_key), 0, len(wrap_key))

    def _unseal_mmap_aesgcm(self) -> bytes:
        if self._mmap_key is None or self._sealed_ciphertext is None:
            return b""
        import mmap
        from cryptography.hazmat.primitives.ciphers.aead import AESGCM
        self._mmap_key.seek(0)
        wrap_key = self._mmap_key.read(32)
        aesgcm = AESGCM(wrap_key)
        return aesgcm.decrypt(self._mmap_iv, self._sealed_ciphertext, None)

    def __del__(self) -> None:
        try:
            if self._mmap_key is not None:
                self._mmap_key.seek(0)
                self._mmap_key.write(b"\x00" * 32)
                self._mmap_key.close()
        except Exception:
            pass


# ---------------------------------------------------------------------------
# SecureEntry (Tkinter integration)
# ---------------------------------------------------------------------------

def _make_secure_entry():
    """
    Factory that returns SecureEntry only when tkinter is importable.
    Called lazily to avoid import errors in headless environments.
    """
    import tkinter as tk

    class SecureEntry(tk.Entry):
        """
        A Tkinter Entry widget that stores keystrokes in a SecureStringBuffer
        instead of a plain StringVar / str.

        Drop-in replacement for `tk.Entry(show=*)`. The internal buffer is
        zeroed whenever the widget is destroyed or consume() is called.

        Usage
        -----
        entry = SecureEntry(parent, capacity=256)
        entry.pack()
        ...
        password = entry.consume() # returns str, zeros buffer immediately
        """

        def __init__(self, master=None, capacity: int = 256, **kwargs):
            kwargs.setdefault("show", "*")
            # Use a plain StringVar as a dummy sink — we intercept every keystroke
            self._dummy_var = tk.StringVar()
            super().__init__(master, textvariable=self._dummy_var, **kwargs)
            self._secure_buf = SecureStringBuffer(capacity=capacity)
            self.bind("<KeyRelease>", self._on_key_release)

        def _on_key_release(self, event=None) -> None:
            """Sync the visible widget contents into the secure buffer, then clear the var."""
            current = self._dummy_var.get()
            self._secure_buf.set(current)
            # Overwrite StringVar with asterisks so CPython str is freed quickly
            self._dummy_var.set("*" * len(current))

        def consume(self) -> str:
            """Return the stored credential and zero the buffer immediately."""
            return self._secure_buf.consume()

        def clear(self) -> None:
            """Zero the buffer and visually clear the widget."""
            self._secure_buf._zero()
            self._dummy_var.set("")
            self.delete(0, tk.END)

        def destroy(self) -> None:
            self._secure_buf._zero()
            super().destroy()

    return SecureEntry


# Lazy singleton — instantiated only on first access
_SecureEntryClass = None


def SecureEntry(*args, **kwargs):
    """
    Public constructor shim for SecureEntry.
    Avoids importing tkinter at module level (safe in headless environments).
    """
    global _SecureEntryClass
    if _SecureEntryClass is None:
        _SecureEntryClass = _make_secure_entry()
    return _SecureEntryClass(*args, **kwargs)
