# engine/kernel/math_engine/organic_baseline_scraper.py
"""
Organic Baseline Scraper -- Threat-Mimicry Calibration Option B.

Instead of anchoring the synthetic fingerprint reference to external cookie/log
datasets (which may be compromised or stale), this module performs lightweight
headless HTTP scraping across a fixed set of standard, non-adversarial public
endpoints and derives a clean telemetry distribution from the *observed* network
behaviour.

The resulting D1-D4 distributions are built from:
 D1 -- full-population response timing + header entropy across all probed URLs
 D2 -- TLS/HTTPS-only subset timing
 D3 -- content-type entropy distribution
 D4 -- a perturbed (rolled) copy of D1 acting as the compromised node surrogate

This module is offline-capable in the sense that it needs no DB access; it
only needs outbound HTTP. If all probes fail (air-gapped environment), it falls
back to Dirichlet priors automatically.

Usage
-----
 from engine.kernel.math_engine.organic_baseline_scraper import build_organic_distributions
 d1, d2, d3, d4 = build_organic_distributions()
"""

from __future__ import annotations

import hashlib
import time
import logging
from typing import List, Tuple, Optional

import numpy as np

logger = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# Public endpoint probe list -- standard, non-external, non-adversarial URLs
# ---------------------------------------------------------------------------
_PROBE_ENDPOINTS: List[str] = [
    "https://httpbin.org/get",
    "https://api.ipify.org?format=json",
    "https://www.cloudflare.com/cdn-cgi/trace",
    "https://httpbin.org/headers",
    "https://httpbin.org/user-agent",
]

_REQUEST_TIMEOUT_S: float = 8.0
_N_BINS: int = 50


# ---------------------------------------------------------------------------
# Internal helpers
# ---------------------------------------------------------------------------

def _probe_endpoint(url: str) -> dict:
    """
    Performs a single GET request and returns a telemetry dict with:
    - latency_ms : round-trip time in milliseconds
    - status_code : HTTP status (0 on failure)
    - is_https : bool
    - header_count : number of response headers
    - content_type_hash : SHA-256 truncated int of Content-Type value
    - body_size_bytes : bytes in response body
    """
    import requests
    result = {
        "latency_ms": 0.0,
        "status_code": 0,
        "is_https": url.startswith("https"),
        "header_count": 0,
        "content_type_hash": 0,
        "body_size_bytes": 0,
    }
    try:
        t0 = time.perf_counter()
        resp = requests.get(
            url,
            timeout=_REQUEST_TIMEOUT_S,
            allow_redirects=True,
            headers={"Accept": "*/*", "Connection": "close"},
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0

        result["latency_ms"] = elapsed_ms
        result["status_code"] = resp.status_code
        result["header_count"] = len(resp.headers)
        ct = resp.headers.get("Content-Type", "")
        result["content_type_hash"] = int(hashlib.sha256(ct.encode()).hexdigest()[:8], 16)
        result["body_size_bytes"] = len(resp.content)
    except Exception as exc:
        logger.debug("[OrganicBaseline] probe failed for %s: %s", url, exc)
    return result


def _build_distribution(values: List[float], n_bins: int = _N_BINS) -> np.ndarray:
    """
    Converts a list of positive float values into a normalised probability
    distribution of length n_bins by discretising into integer bins.
    """
    if not values:
        return np.ones(n_bins, dtype=np.float64) / n_bins

    magnitudes = np.abs(np.asarray(list(values), dtype=np.float64))
    peak = float(magnitudes.max())
    if not np.isfinite(peak) or peak <= 0.0:
        # Every observation is zero: a single occupied bin carries no ordering
        # information, so a uniform reference is the honest answer.
        return np.ones(n_bins, dtype=np.float64) / n_bins

    # Scale each observation into its proportional bin. A modulo projection
    # would fold every value above one bin width into bin 0 (integer inputs such
    # as the content-type hash land there for every sample), which destroys the
    # distribution instead of describing it.
    arr = np.zeros(n_bins, dtype=np.float64)
    indices = np.minimum((magnitudes / peak * (n_bins - 1)).astype(int), n_bins - 1)
    for index in indices:
        arr[index] += 1.0

    total = arr.sum()
    if total == 0:
        return np.ones(n_bins, dtype=np.float64) / n_bins
    return arr / total


# ---------------------------------------------------------------------------
# Public API
# ---------------------------------------------------------------------------

def build_organic_distributions(
    endpoints: Optional[List[str]] = None,
    n_bins: int = _N_BINS,
) -> Tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """
    Probe the configured endpoints and return four reference distributions
    (D1, D2, D3, D4) suitable for use with load_telemetry_distributions.

    Parameters
    ----------
    endpoints:
        Optional override list of URLs. Defaults to _PROBE_ENDPOINTS.
    n_bins:
        Number of bins in each output distribution vector (default 50).

    Returns
    -------
    (D1, D2, D3, D4) : tuple of np.ndarray, each of shape (n_bins,), normalised.
    """
    urls = endpoints or _PROBE_ENDPOINTS
    telemetry: List[dict] = []

    for url in urls:
        obs = _probe_endpoint(url)
        if obs["status_code"] != 0:
            telemetry.append(obs)
        else:
            logger.warning("[OrganicBaseline] skipping failed probe: %s", url)

    if not telemetry:
        logger.warning(
            "[OrganicBaseline] all probes failed -- falling back to Dirichlet priors"
        )
        np.random.seed(0)
        d1 = np.random.dirichlet(np.ones(n_bins))
        d2 = np.random.dirichlet(np.ones(n_bins))
        d3 = np.random.dirichlet(np.ones(n_bins))
        d4 = np.roll(d1, n_bins // 5)
        d4 /= d4.sum()
        return d1, d2, d3, d4

    # D1 -- full population latency distribution
    all_latencies = [t["latency_ms"] for t in telemetry]
    d1 = _build_distribution(all_latencies, n_bins)

    # D2 -- HTTPS-only latency distribution
    https_latencies = [t["latency_ms"] for t in telemetry if t["is_https"]]
    d2 = _build_distribution(https_latencies, n_bins) if https_latencies else d1.copy()

    # D3 -- content-type entropy (header count x content_type_hash modular)
    ct_vals = [
        float(t["content_type_hash"] % 10_000) + float(t["header_count"]) * 100.0
        for t in telemetry
    ]
    d3 = _build_distribution(ct_vals, n_bins)

    # D4 -- perturbed D1 (compromised node surrogate, decoupled from cookies)
    d4 = np.roll(d1, n_bins // 5)
    d4 /= d4.sum()

    logger.info(
        "[OrganicBaseline] built distributions from %d successful probes (D1 max=%.4f)",
        len(telemetry),
        float(d1.max()),
    )
    return d1, d2, d3, d4
