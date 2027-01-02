"""One-at-a-time CAPTCHA solver extension rotation (Python parity layer).

The canonical catalogue, selection policy, and telemetry live in Rust
(``uc-env::solvers`` and ``uc-captcha::solver_rotation``). The legacy Python
pipeline still runs the Tkinter validator, so it must obey the same rule: never
load two solver extensions in one Chrome instance. This module reads and writes
the *same* state document (``engine/registry/solver_rotation.json``) with the
same field names, so a run that mixes the Rust engine and the Python dashboard
keeps one coherent rotation history.

Responsibilities
----------------
* Mirror the seven Chrome Web Store solver definitions (slug, store ID, name,
  priority, capabilities, host scope, credential requirements).
* Classify an unpacked extension directory (``uc-solver-<slug>-<id>_<hash>`` or
  a store-style folder name) back to its catalogue entry.
* Select the next solver for a session, respecting capabilities, host scope,
  credentials, and cooldowns.
* Record selections and outcomes with exponential cooldown and bounded history.
* Persist atomically with a ``.bak`` rotation, exactly like the Rust writer.
"""

from __future__ import annotations

import json
import os
import time
from dataclasses import dataclass, field
from typing import Iterable, Optional

STATE_FILE = "solver_rotation.json"
STATE_VERSION = 1
DEFAULT_COOLDOWN_MS = 120_000
DEFAULT_MAX_COOLDOWN_MS = 3_600_000
DEFAULT_MAX_HISTORY = 256
MAX_COOLDOWN_EXPONENT = 8

CAPABILITY_FOR_KIND = {
    "recaptcha": "recaptcha",
    "hcaptcha": "hcaptcha",
    "turnstile": "turnstile",
    "image_text": "image_text",
    "image_grid": "image_grid",
    "numeric_text": "numeric_text",
    "slider": "slider",
    "site_login": "site_autofill",
    # Detection-only extensions answer to their own task kind; without this
    # mapping the `include_detection_only` policy could never take effect.
    "detection": "detection",
}

SECRET_ENV = {
    # Any one of these enables the universal BYOK path (mirrors
    # `uc_core::ai::PROVIDERS`); local runtimes also accept their base URL.
    "auto-captcha-llm": (
        "UC_OPENAI_API_KEY",
        "OPENAI_API_KEY",
        "UC_ANTHROPIC_API_KEY",
        "ANTHROPIC_API_KEY",
        "CLAUDE_API_KEY",
        "UC_GEMINI_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "GOOGLE_GENERATIVE_AI_API_KEY",
        "UC_OPENROUTER_API_KEY",
        "OPENROUTER_API_KEY",
        "UC_XAI_API_KEY",
        "XAI_API_KEY",
        "GROK_API_KEY",
        "UC_AZURE_OPENAI_API_KEY",
        "AZURE_OPENAI_API_KEY",
        "UC_VERTEX_API_KEY",
        "VERTEX_API_KEY",
        "UC_GROQ_API_KEY",
        "GROQ_API_KEY",
        "UC_MISTRAL_API_KEY",
        "MISTRAL_API_KEY",
        "UC_COHERE_API_KEY",
        "COHERE_API_KEY",
        "CO_API_KEY",
        "UC_DEEPSEEK_API_KEY",
        "DEEPSEEK_API_KEY",
        "UC_TOGETHER_API_KEY",
        "TOGETHER_API_KEY",
        "TOGETHER_AI_API_KEY",
        "UC_FIREWORKS_API_KEY",
        "FIREWORKS_API_KEY",
        "UC_PERPLEXITY_API_KEY",
        "PERPLEXITY_API_KEY",
        "PPLX_API_KEY",
        "UC_CEREBRAS_API_KEY",
        "CEREBRAS_API_KEY",
        "UC_SAMBANOVA_API_KEY",
        "SAMBANOVA_API_KEY",
        "UC_HYPERBOLIC_API_KEY",
        "HYPERBOLIC_API_KEY",
        "UC_NOVITA_API_KEY",
        "NOVITA_API_KEY",
        "UC_CLOUDFLARE_API_TOKEN",
        "CLOUDFLARE_API_TOKEN",
        "CF_API_TOKEN",
        "UC_BEDROCK_API_KEY",
        "AWS_BEARER_TOKEN_BEDROCK",
        "BEDROCK_API_KEY",
        "UC_OLLAMA_API_KEY",
        "OLLAMA_API_KEY",
        "UC_LMSTUDIO_API_KEY",
        "LMSTUDIO_API_KEY",
        "UC_AI_API_KEY",
        "AI_API_KEY",
        "OLLAMA_BASE_URL",
        "LMSTUDIO_BASE_URL",
    ),
}


@dataclass(frozen=True)
class SolverExtension:
    """One replacement solver, mirroring ``uc_env::solvers::SolverExtension``."""

    slug: str
    extension_id: str
    name: str
    priority: int
    fragments: tuple[str, ...]
    capabilities: tuple[str, ...]
    host_patterns: tuple[str, ...] = ()
    requires_credentials: bool = False

    def matches_host(self, host: Optional[str]) -> bool:
        if not self.host_patterns:
            return True
        if not host:
            return False
        candidate = host.strip().rstrip(".").lower()
        for pattern in self.host_patterns:
            pattern = pattern.strip().rstrip(".").lower()
            if not pattern:
                continue
            if pattern == "*" or candidate == pattern or candidate.endswith("." + pattern):
                return True
        return False

    def handles(self, kind: str) -> bool:
        capability = CAPABILITY_FOR_KIND.get(kind)
        return capability is not None and capability in self.capabilities

    @property
    def detection_only(self) -> bool:
        return all(capability == "detection" for capability in self.capabilities)


SOLVER_CATALOGUE: tuple[SolverExtension, ...] = (
    SolverExtension(
        slug="raptor-recaptcha",
        extension_id="iomcoelgdkghlligeempdbfcaobodacg",
        name="Free AI ReCaptcha Solver by Raptor (Captcha Plugin)",
        priority=10,
        fragments=("free ai recaptcha solver", "recaptcha solver by raptor", "free-ai-recaptcha-solver"),
        capabilities=("recaptcha", "detection"),
    ),
    SolverExtension(
        slug="raptor-turnstile",
        extension_id="ijmhjekchmipnifjiahkapifokdffffo",
        name="Captcha Plugin: Turnstile Solver by Raptor",
        priority=12,
        fragments=("turnstile solver by raptor", "captcha plugin turnstile", "turnstile solver"),
        capabilities=("turnstile", "detection"),
    ),
    SolverExtension(
        slug="nonecap-hcaptcha",
        extension_id="kahepbmokpbbkfognbmimpmnlfibcolf",
        name="hCaptcha Solver by NoneCap",
        priority=14,
        fragments=("hcaptcha solver by nonecap", "hcaptcha solver", "nonecap"),
        capabilities=("hcaptcha", "detection"),
    ),
    SolverExtension(
        slug="inpainting-slider",
        extension_id="",
        name="UC Inpainting Slider Solver",
        priority=16,
        fragments=("uc inpainting slider", "inpainting slider", "inpainting_slider"),
        capabilities=("slider", "detection"),
    ),
    SolverExtension(
        slug="captcha-helper",
        extension_id="jdpjgicecfidnfbpfdnihpjhpjcahada",
        name="Captcha Helper",
        priority=20,
        fragments=("captcha helper", "本地验证码助手"),
        capabilities=("image_text", "numeric_text", "image_grid", "slider", "detection"),
    ),
    SolverExtension(
        slug="captchax",
        extension_id="chfieifmclkhjakoadihfkiengbokicf",
        name="CaptchaX - Auto CAPTCHA Recognition",
        priority=24,
        fragments=("captchax", "auto captcha recognition"),
        capabilities=("image_text", "detection"),
    ),
    SolverExtension(
        slug="blazcaptcha",
        extension_id="gkmfeoalfalpfokmllngkdolbahpjjba",
        name="BlazCaptcha: Free and Lightweight Image Captcha Solver",
        priority=28,
        fragments=("blazcaptcha", "free and lightweight image captcha solver"),
        capabilities=("image_text", "detection"),
    ),
    SolverExtension(
        slug="auto-captcha-llm",
        extension_id="opmhaocokfchpadepjolomhlgeopjdgo",
        name="Auto CAPTCHA with LLM",
        priority=32,
        fragments=("auto captcha with llm", "numerical captchas"),
        capabilities=("numeric_text", "image_text"),
        requires_credentials=True,
    ),
    SolverExtension(
        slug="rea-extractor",
        extension_id="",
        name="REA Polymorphic Network, CSS, API & Full-Spectrum Extractor",
        priority=36,
        fragments=(
            "rea polymorphic network",
            "full-spectrum extractor",
            "rea-chrome-extension",
        ),
        capabilities=("capture", "detection"),
    ),
    SolverExtension(
        slug="universal-captcha-detector",
        extension_id="hkcccjmddpbainifnoomlihpiolmkkpi",
        name="Universal CAPTCHA Detector",
        priority=40,
        fragments=("universal captcha detector", "notifies you when a captcha"),
        capabilities=("detection",),
    ),
)

BY_SLUG = {solver.slug: solver for solver in SOLVER_CATALOGUE}
BY_ID = {solver.extension_id: solver for solver in SOLVER_CATALOGUE}

DEFAULT_POLICY = {
    "max_consecutive_failures": 1,
    "cooldown_ms": DEFAULT_COOLDOWN_MS,
    "max_cooldown_ms": DEFAULT_MAX_COOLDOWN_MS,
    "max_history": DEFAULT_MAX_HISTORY,
    "retry_when_all_cooling": True,
    "include_detection_only": False,
    "host_specific_first": True,
}


def _normalise_text(value: str) -> str:
    """Lowercase, keep alphanumerics, collapse every other run to one space."""
    import re

    return re.sub(r"[^0-9a-z\u4e00-\u9fff]+", " ", value.lower()).strip()


def solver_for_text(*values: str) -> Optional[SolverExtension]:
    """Catalogue entry named by a manifest name, description, or directory name."""
    haystack = _normalise_text(" ".join(value for value in values if value))
    if not haystack:
        return None
    for solver in SOLVER_CATALOGUE:
        needles = list(solver.fragments) + [solver.slug, solver.extension_id]
        for needle in needles:
            if needle and _normalise_text(needle) in haystack:
                return solver
    return None


def solver_for_dir(directory: str) -> Optional[SolverExtension]:
    """Catalogue entry for an unpacked extension directory."""
    name = os.path.basename(os.path.normpath(directory))
    solver = solver_for_text(name)
    if solver is not None:
        return solver
    manifest_path = os.path.join(directory, "manifest.json")
    try:
        with open(manifest_path, "r", encoding="utf-8-sig") as handle:
            manifest = json.load(handle)
    except (OSError, ValueError):
        return None
    return solver_for_text(str(manifest.get("name", "")), str(manifest.get("description", "")))


def state_path(project_root: str) -> str:
    return os.path.join(project_root, "engine", "registry", STATE_FILE)


def default_state() -> dict:
    return {
        "version": STATE_VERSION,
        "active": None,
        "cursor": 0,
        "stats": {},
        "history": [],
        "policy": dict(DEFAULT_POLICY),
    }


def _normalise_state(raw: object) -> dict:
    state = default_state()
    if not isinstance(raw, dict):
        return state
    state["version"] = STATE_VERSION
    active = raw.get("active")
    state["active"] = active if isinstance(active, str) and active in BY_SLUG else None
    cursor = raw.get("cursor")
    if isinstance(cursor, int) and cursor >= 0:
        state["cursor"] = cursor % len(SOLVER_CATALOGUE)
    policy = raw.get("policy")
    if isinstance(policy, dict):
        for key, default in DEFAULT_POLICY.items():
            value = policy.get(key, default)
            if isinstance(default, bool):
                state["policy"][key] = bool(value)
            elif isinstance(value, int) and value > 0:
                state["policy"][key] = value
    stats = raw.get("stats")
    if isinstance(stats, dict):
        for slug, record in stats.items():
            if slug not in BY_SLUG or not isinstance(record, dict):
                continue
            state["stats"][slug] = {
                "attempts": int(record.get("attempts", 0) or 0),
                "successes": int(record.get("successes", 0) or 0),
                "failures": int(record.get("failures", 0) or 0),
                "consecutive_failures": int(record.get("consecutive_failures", 0) or 0),
                "last_attempt_at_ms": record.get("last_attempt_at_ms"),
                "cooldown_until_ms": int(record.get("cooldown_until_ms", 0) or 0),
                "total_latency_ms": int(record.get("total_latency_ms", 0) or 0),
                "last_failure": record.get("last_failure"),
            }
    history = raw.get("history")
    if isinstance(history, list):
        limit = state["policy"]["max_history"]
        state["history"] = [event for event in history if isinstance(event, dict)][-limit:]
    return state


def load_state(project_root: str) -> dict:
    """Read the rotation state, tolerating absence and corruption."""
    path = state_path(project_root)
    if not os.path.isfile(path):
        return default_state()
    try:
        with open(path, "r", encoding="utf-8") as handle:
            return _normalise_state(json.load(handle))
    except (OSError, ValueError) as error:
        corrupt = os.path.splitext(path)[0] + ".json.corrupt"
        try:
            os.replace(path, corrupt)
        except OSError:
            pass
        print(f"[SolverRotation] Moved unreadable state to {corrupt}: {error}")
        return default_state()


def save_state(project_root: str, state: dict) -> str:
    """Atomically write the state with a ``.bak`` rotation."""
    path = state_path(project_root)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    normalised = _normalise_state(state)
    temporary = path + ".tmp"
    with open(temporary, "w", encoding="utf-8") as handle:
        json.dump(normalised, handle, indent=2)
        handle.flush()
        os.fsync(handle.fileno())
    backup = path + ".bak"
    if os.path.isfile(path):
        try:
            os.replace(path, backup)
        except OSError:
            pass
    os.replace(temporary, path)
    return path


def now_ms() -> int:
    return int(time.time() * 1000)


def _cooldown_for(policy: dict, consecutive: int) -> int:
    threshold = max(1, int(policy.get("max_consecutive_failures", 1)))
    exponent = min(max(0, consecutive - threshold), MAX_COOLDOWN_EXPONENT)
    return min(int(policy.get("cooldown_ms", DEFAULT_COOLDOWN_MS)) * (2 ** exponent), int(policy.get("max_cooldown_ms", DEFAULT_MAX_COOLDOWN_MS)))


def _credentials_present(solver: SolverExtension) -> bool:
    if not solver.requires_credentials:
        return True
    names = SECRET_ENV.get(solver.slug, ())
    if solver.slug == "auto-captcha-llm":
        return any(os.environ.get(name, "").strip() for name in names)
    return all(os.environ.get(name, "").strip() for name in names)


def _ranked(
    kind: str,
    host: Optional[str],
    policy: dict,
    only_slugs: Optional[set[str]] = None,
) -> list[SolverExtension]:
    candidates = []
    for solver in SOLVER_CATALOGUE:
        if only_slugs is not None and solver.slug not in only_slugs:
            continue
        if solver.detection_only and not policy.get("include_detection_only", False):
            continue
        if not solver.handles(kind):
            continue
        if not solver.matches_host(host):
            continue
        if not _credentials_present(solver):
            continue
        candidates.append(solver)

    def sort_key(solver: SolverExtension):
        host_specific = 1 if (policy.get("host_specific_first", True) and host and solver.host_patterns and solver.matches_host(host)) else 0
        return (-host_specific, solver.priority, solver.slug)

    candidates.sort(key=sort_key)
    return candidates


def select_solver(
    project_root: str,
    kind: str = "image_text",
    host: Optional[str] = None,
    advance: bool = True,
    now: Optional[int] = None,
    only_slugs: Optional[set[str]] = None,
) -> Optional[SolverExtension]:
    """Choose one solver for the next session and persist the selection.

    ``only_slugs`` restricts the choice to solvers whose unpacked directory is
    actually present, so the cursor advances within the launchable set rather
    than pointing at a solver that cannot be loaded.
    """
    timestamp = now if now is not None else now_ms()
    state = load_state(project_root)
    candidates = _ranked(kind, host, state["policy"], only_slugs)
    if not candidates:
        return None
    start = state["cursor"] % len(candidates)
    chosen_index = None
    for offset in range(len(candidates)):
        index = (start + offset) % len(candidates)
        stats = state["stats"].get(candidates[index].slug, {})
        if int(stats.get("cooldown_until_ms", 0) or 0) > timestamp:
            continue
        chosen_index = index
        break
    if chosen_index is None:
        chosen_index = start
    chosen = candidates[chosen_index]
    stats = state["stats"].setdefault(
        chosen.slug,
        {
            "attempts": 0,
            "successes": 0,
            "failures": 0,
            "consecutive_failures": 0,
            "last_attempt_at_ms": None,
            "cooldown_until_ms": 0,
            "total_latency_ms": 0,
            "last_failure": None,
        },
    )
    stats["attempts"] = max(int(stats["attempts"]) + 1, int(stats["successes"]) + int(stats["failures"]) + 1)
    stats["last_attempt_at_ms"] = timestamp
    if advance:
        state["cursor"] = (chosen_index + 1) % len(candidates)
    state["history"].append(
        {
            "at_ms": timestamp,
            "solver": chosen.slug,
            "action": "selected",
            "detail": f"python session kind={kind} host={host or '*'}",
        }
    )
    state["history"] = state["history"][-int(state["policy"]["max_history"]):]
    save_state(project_root, state)
    return chosen


def record_outcome(
    project_root: str,
    slug: str,
    success: bool,
    detail: Optional[str] = None,
    latency_ms: int = 0,
    now: Optional[int] = None,
) -> dict:
    """Record a success or failure for `slug`, matching the Rust policy."""
    solver = BY_SLUG.get(slug)
    if solver is None:
        raise ValueError(f"unknown solver {slug!r}")
    timestamp = now if now is not None else now_ms()
    state = load_state(project_root)
    stats = state["stats"].setdefault(
        slug,
        {
            "attempts": 0,
            "successes": 0,
            "failures": 0,
            "consecutive_failures": 0,
            "last_attempt_at_ms": None,
            "cooldown_until_ms": 0,
            "total_latency_ms": 0,
            "last_failure": None,
        },
    )
    if success:
        stats["successes"] = int(stats["successes"]) + 1
        stats["consecutive_failures"] = 0
        stats["cooldown_until_ms"] = 0
        stats["total_latency_ms"] = int(stats.get("total_latency_ms", 0) or 0) + max(0, int(latency_ms))
        stats["attempts"] = max(int(stats["attempts"]), int(stats["successes"]) + int(stats["failures"]))
        state["active"] = slug
        action = "succeeded"
    else:
        stats["failures"] = int(stats["failures"]) + 1
        stats["consecutive_failures"] = int(stats.get("consecutive_failures", 0) or 0) + 1
        stats["cooldown_until_ms"] = timestamp + _cooldown_for(state["policy"], stats["consecutive_failures"])
        stats["last_failure"] = detail or "unspecified"
        stats["attempts"] = max(int(stats["attempts"]), int(stats["successes"]) + int(stats["failures"]))
        state["active"] = None
        action = "failed"
    stats["last_attempt_at_ms"] = timestamp
    state["history"].append(
        {"at_ms": timestamp, "solver": slug, "action": action, "detail": detail}
    )
    state["history"] = state["history"][-int(state["policy"]["max_history"]):]
    save_state(project_root, state)
    return state


def reset_rotation(project_root: str, now: Optional[int] = None) -> dict:
    """Clear statistics and history, keeping the policy."""
    timestamp = now if now is not None else now_ms()
    state = load_state(project_root)
    policy = state["policy"]
    fresh = default_state()
    fresh["policy"] = policy
    fresh["history"] = [{"at_ms": timestamp, "solver": "*", "action": "reset", "detail": None}]
    save_state(project_root, fresh)
    return fresh


def plan_launch_dirs(
    project_root: str,
    ext_dirs: Iterable[str],
    active_slug: Optional[str] = None,
    kind: Optional[str] = None,
    host: Optional[str] = None,
) -> tuple[list[str], list[str], Optional[str]]:
    """Keep exactly one solver directory plus every non-solver directory.

    Returns ``(kept, excluded, active_slug)``.
    """
    kept: list[str] = []
    solver_dirs: list[tuple[str, SolverExtension]] = []
    for directory in ext_dirs:
        solver = solver_for_dir(directory)
        if solver is None:
            kept.append(directory)
        else:
            solver_dirs.append((directory, solver))
    if not solver_dirs:
        return kept, [], None
    solver_dirs.sort(key=lambda item: (item[1].priority, item[1].slug))
    chosen: Optional[tuple[str, SolverExtension]] = None
    if active_slug:
        chosen = next((item for item in solver_dirs if item[1].slug == active_slug), None)
    if chosen is None:
        selection = select_solver(
            project_root,
            kind=kind or "image_text",
            host=host,
            only_slugs={solver.slug for _directory, solver in solver_dirs},
        )
        if selection is not None:
            chosen = next((item for item in solver_dirs if item[1].slug == selection.slug), None)
    if chosen is None:
        chosen = solver_dirs[0]
    kept.append(chosen[0])
    excluded = [directory for directory, solver in solver_dirs if solver.slug != chosen[1].slug]
    return kept, excluded, chosen[1].slug
