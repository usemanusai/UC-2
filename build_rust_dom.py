#!/usr/bin/env python3
"""
build_rust_dom.py
=================
One-shot build helper for the rust_dom PyO3 extension.

Usage
-----
 python build_rust_dom.py

Requirements
------------
* Rust toolchain (rustup + cargo): https://rustup.rs/
* maturin (installed automatically by this script if missing):
 pip install maturin

What it does
------------
1. Installs maturin if not present.
2. Runs maturin develop --release inside engine/kernel/rust_dom/,
 which compiles the Rust crate and installs the .pyd/.so directly
 into the current Python interpreter site-packages so that
 from rust_dom import zss_ted_rust works immediately.
3. Prints confirmation or a clear error message.
"""

import subprocess
import sys
import os

CRATE_DIR = os.path.join(
    os.path.dirname(os.path.abspath(__file__)),
    "engine", "kernel", "rust_dom",
)


def ensure_maturin() -> None:
    """Install maturin into the current interpreter if not already present."""
    try:
        import maturin  # noqa: F401
    except ImportError:
        print("[build_rust_dom] maturin not found — installing via pip...")
        subprocess.check_call(
            [sys.executable, "-m", "pip", "install", "maturin"],
            stdout=sys.stdout,
            stderr=sys.stderr,
        )
        print("[build_rust_dom] maturin installed.")


def build() -> None:
    ensure_maturin()
    print(f"[build_rust_dom] Building Rust crate at: {CRATE_DIR}")
    subprocess.check_call(
        [sys.executable, "-m", "maturin", "develop", "--release"],
        cwd=CRATE_DIR,
        stdout=sys.stdout,
        stderr=sys.stderr,
    )
    print("[build_rust_dom] Build complete. rust_dom is now importable.")


if __name__ == "__main__":
    try:
        build()
    except subprocess.CalledProcessError as exc:
        print(f"[build_rust_dom] BUILD FAILED (exit {exc.returncode}).")
        print("Make sure the Rust toolchain is installed: https://rustup.rs/")
        sys.exit(exc.returncode)
