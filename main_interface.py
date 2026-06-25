import os
import sys
import tkinter as tk
from tkinter import messagebox
import webbrowser
import subprocess
import platform
import threading
import logging
from functools import partial

# Standardize path resolution early
try:
    import locator
except ImportError:
    # If locator fails, we are in deep trouble, but let's try to add parent to path
    from pathlib import Path
    sys.path.append(str(Path(__file__).parent))
    import locator

try:
    from engine.kernel.model_orchestrator import ModelOrchestrator
except ImportError:
    # Fallback if engine is not yet properly in path
    ModelOrchestrator = None

# Configure logging
logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s - %(levelname)s - %(message)s",
    handlers=[
        logging.FileHandler("application.log"),
        logging.StreamHandler(sys.stdout)
    ]
)

def open_html_file():
    """Open the info.html file in the default browser."""
    try:
        html_path = locator.get_absolute_path("resources/info.html")
        webbrowser.open(html_path)
        logging.info("Opened info.html in the default browser.")
    except Exception as e:
        logging.error(f"Failed to open info.html: {e}")
        messagebox.showerror("Error", f"Failed to open info.html: {e}")

def check_python_version():
    """Checks if Python 3.11 or higher is installed."""
    python_version = platform.python_version()
    major, minor, micro = map(int, python_version.split('.'))
    if (major, minor) < (3, 11):
        logging.warning(f"Python 3.11 or higher is required. You have {python_version} installed.")
        message = (
            f"Python 3.11+ is required.\nYou have {python_version} installed.\n"
            "Please download Python 3.11 or higher from: https://www.python.org/downloads/"
        )
        messagebox.showerror("Python Version Mismatch", message)
        sys.exit(1)
    logging.info(f"Python version {python_version} is compatible.")

def install_or_upgrade_package(package_name, upgrade=False):
    """Installs or upgrades a single pip package. Silent output to avoid console spam."""
    _kwargs = dict(
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=180,
    )
    cmd = [sys.executable, "-m", "pip", "install"]
    if upgrade:
        cmd.append("--upgrade")
    cmd.append(package_name)
    try:
        subprocess.check_call(cmd, **_kwargs)
        verb = "upgraded" if upgrade else "installed"
        logging.info(f"[Deps] {package_name} {verb} successfully.")
        return True
    except Exception as e:
        logging.error(f"[Deps] Failed to {'upgrade' if upgrade else 'install'} {package_name}: {e}")
        return False


def check_package_installed_upgraded(package_name):
    """Checks if a package is installed and up-to-date."""
    try:
        subprocess.check_output(
            [sys.executable, "-m", "pip", "show", package_name],
            stderr=subprocess.DEVNULL,
            timeout=15,
        )
    except subprocess.CalledProcessError:
        logging.info(f"[Deps] {package_name} not found. Attempting to install.")
        install_or_upgrade_package(package_name)


def _get_outdated_packages():
    """Returns the set of pip package names that have a newer PyPI version available."""
    try:
        result = subprocess.run(
            [sys.executable, "-m", "pip", "list", "--outdated", "--format=json"],
            capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL,
        )
        if result.returncode == 0 and result.stdout.strip():
            import json
            data = json.loads(result.stdout)
            return {entry["name"].lower() for entry in data if isinstance(entry, dict)}
    except Exception as e:
        logging.warning(f"[Deps] Could not fetch outdated packages: {e}")
    return set()


def check_requirements():
    """
    Startup dependency check — runs in a background daemon thread.

    Phase 1: install any missing packages (importlib fast-path check).
    Phase 2: run `pip list --outdated` once and upgrade any tracked packages
             that have a newer version on PyPI.
    """
    check_python_version()

    # ── Canonical package list (mirrors requirements.txt) ─────────────────────
    _IMPORT_NAME_MAP = {
        "selenium":                   "selenium",
        "webdriver-manager":          "webdriver_manager",
        "undetected-chromedriver":    "undetected_chromedriver",
        "chromedriver-autoinstaller": "chromedriver_autoinstaller",
        "requests":                   "requests",
        "httpx":                      "httpx",
        "colorama":                   "colorama",
        "pyautogui":                  "pyautogui",
        "Pillow":                     "PIL",
        "nest-asyncio":               "nest_asyncio",
        "numpy":                      "numpy",
        "scipy":                      "scipy",
        "scikit-learn":               "sklearn",
        "umap-learn":                 "umap",
        "gudhi":                      "gudhi",
        "cryptography":               "cryptography",
        "argon2-cffi":                "argon2",
        "z3-solver":                  "z3",
        "selenium-stealth":           "selenium_stealth",
        "selenium-driverless":        "selenium_driverless",
    }
    if platform.system() == "Windows":
        _IMPORT_NAME_MAP["pywin32"] = "win32api"

    packages = list(_IMPORT_NAME_MAP.keys())

    def check_all():
        import importlib.util

        # Phase 1 — install missing
        missing = []
        present = []
        for pkg in packages:
            import_name = _IMPORT_NAME_MAP.get(pkg, pkg.lower().replace("-", "_"))
            try:
                spec = importlib.util.find_spec(import_name)
            except (ModuleNotFoundError, ValueError):
                spec = None
            if spec is not None:
                present.append(pkg)
            else:
                missing.append(pkg)

        logging.info(f"[Deps] {len(present)} package(s) already installed.")
        for pkg in missing:
            logging.info(f"[Deps] {pkg} not found — installing...")
            install_or_upgrade_package(pkg)

        # Phase 2 — upgrade outdated
        logging.info("[Deps] Checking PyPI for updates...")
        outdated = _get_outdated_packages()
        if outdated:
            upgradeable = [
                p for p in packages
                if p.lower() in outdated or p.lower().replace("-", "_") in outdated
            ]
            if upgradeable:
                logging.info(f"[Deps] Upgrading {len(upgradeable)} outdated package(s): {', '.join(upgradeable)}")
                for pkg in upgradeable:
                    install_or_upgrade_package(pkg, upgrade=True)
            else:
                logging.info("[Deps] All tracked packages are up to date.")
        else:
            logging.info("[Deps] All packages are up to date.")

        logging.info("[Deps] Startup dependency check complete.")

    thread = threading.Thread(target=check_all, daemon=True)
    thread.start()

def run_script(script_name):
    """Run a script asynchronously."""
    try:
        import os as _os
        script_path = locator.get_absolute_path(script_name)
        if not _os.path.exists(script_path):
            raise FileNotFoundError(f"Selected module script not found at {script_path}")
        subprocess.Popen([sys.executable, script_path, "--no-warn-script-location"])
        logging.info(f"Executed script: {script_path}")
    except Exception as e:
        logging.error(f"Error executing script: {script_name}. Exception: {e}")
        messagebox.showerror("Script Error", f"Error executing script: {script_name}\nException: {e}")


def run_system_audit():
    """Crawls directories to build a System_Audit_Log.json to prevent V1 contamination."""
    try:
        import hashlib
        import json
        audit_log = {}
        for root_dir, dirs, files in os.walk(locator.get_absolute_path(".")):
            for file in files:
                try:
                    fpath = os.path.join(root_dir, file)
                    with open(fpath, "rb") as f:
                        fhash = hashlib.md5(f.read()).hexdigest()
                    audit_log[fpath] = fhash
                except Exception:
                    pass
        with open("System_Audit_Log.json", "w") as f:
            json.dump(audit_log, f, indent=4)
        logging.info("System_Audit_Log.json successfully generated.")
    except Exception as e:
        logging.error(f"Failed to run System Audit: {e}")


def launch_validator_v2(root):
    """Logic to terminate current main menu and hand off process to V2."""
    try:
        script_path = locator.get_absolute_path("validator_pro_v2.py")
        subprocess.Popen([sys.executable, script_path, "--no-warn-script-location"])
        logging.info(f"Handoff to {script_path} successful. Terminating main menu.")
        root.destroy()
        sys.exit(0)
    except Exception as e:
        logging.error(f"Failed to launch V2: {e}")
        messagebox.showerror("Error", f"Failed to launch Validator Pro V2: {e}")


def create_button(root, text, script_name, row, column, custom_command=None):
    """Create a styled button to run a script."""
    cmd = custom_command if custom_command else partial(run_script, script_name)
    button = tk.Button(
        root,
        text=text,
        command=cmd,
        bg="#1e1e1e",
        fg="#ffffff",
        font=("Inter", 10, "bold"),
        relief=tk.FLAT,
        borderwidth=0,
        padx=15,
        pady=10,
        activebackground="#00adb5",
        activeforeground="#121212",
    )
    button.grid(row=row, column=column, padx=5, pady=5, sticky="ew")
    if text == "VALIDATOR PRO V2":
        button.configure(bg="#8B5CF6", activebackground="#7C3AED")


def main_gui():
    """Main GUI Function."""
    root = tk.Tk()
    root.title(" | Portfolio")
    root.geometry("1000x500")
    root.configure(bg="#121212")

    # Configure grid
    for i in range(9):
        root.grid_rowconfigure(i, weight=1)
    for j in range(2):
        root.grid_columnconfigure(j, weight=1)

    # Info & Instructions Button
    info_button = tk.Button(
        root,
        text="INFO & INSTRUCTIONS",
        command=open_html_file,
        bg="#00adb5",
        fg="#121212",
        font=("Inter", 12, "bold"),
        relief=tk.FLAT,
        borderwidth=0,
        padx=15,
        pady=10,
        activebackground="#008a91"
    )
    info_button.grid(row=7, column=0, columnspan=2, padx=10, pady=20, sticky="ew")

    # Script Buttons
    scripts = [
        ("LEGACY MODULE", "engine/registry/legacy_settings.py", 1, 0),
        ("PROCESSOR", "engine/kernel/processor.py", 2, 0),
        ("MODERN MODULE", "engine/registry/modern_settings.py", 3, 0),
        ("PROCESSOR V1", "engine/kernel/processor_v1.py", 4, 0),
        ("PROCESSOR V2", "engine/kernel/processor_v2.py", 5, 0),
        ("VALIDATOR PRO V1", "validator_pro.py", 6, 0),
        ("VALIDATOR PRO V2", "validator_pro_v2.py", 6, 1),
        ("CLEANER", "engine/kernel/cleaner.py", 1, 1),
        ("TOOLKIT", "engine/kernel/toolkit.py", 2, 1),
        ("WEB UPDATER", "engine/utils/web_updater.py", 3, 1),
        ("DRIVER UPDATER", "engine/utils/driver_updater.py", 4, 1),
        ("PROFILE EDITOR", "engine/utils/profile_editor.py", 5, 1),
        ("HETZNER DB FETCHER", "engine/remote_db_client.py", 8, 0)
    ]

    for text, script, row, column in scripts:
        if text == "VALIDATOR PRO V2":
            create_button(root, text, script, row, column, custom_command=partial(launch_validator_v2, root))
        else:
            create_button(root, text, script, row, column)

    # Sync models if orchestrator is loaded
    if ModelOrchestrator:
        sync_thread = threading.Thread(target=ModelOrchestrator.sync_models, daemon=True)
        sync_thread.start()
    
    root.mainloop()

def main():
    """Main entry point of the application."""
    try:
        check_requirements()
        main_gui()
    except Exception as e:
        logging.critical(f"An unexpected error occurred: {e}")
        messagebox.showerror("Critical Error", f"An unexpected error occurred: {sys.exc_info()[1]}")
        sys.exit(1)

if __name__ == "__main__":
    main()
