"""Coverage for engine.kernel.math_engine.organic_baseline_scraper.

Probes run against a local HTTP server so the telemetry path is exercised for
real, and the air-gapped path is exercised against a genuinely closed port.
Every returned vector is checked as a probability distribution, because
``load_telemetry_distributions`` consumes it as one.
"""

from __future__ import annotations

import hashlib
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import numpy as np
import pytest

from engine.kernel.math_engine import organic_baseline_scraper as scraper

pytestmark = pytest.mark.network

N_BINS = scraper._N_BINS


class _ProbeServer:
    """Local server that answers every path with a JSON body."""

    def __init__(self, body=b'{"ok": true}', content_type="application/json"):
        self.body = body
        self.content_type = content_type
        self.requests: list = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):  # noqa: N802 - http.server API
                server.requests.append(self.path)
                self.send_response(200)
                self.send_header("Content-Type", server.content_type)
                self.send_header("X-Probe", "1")
                self.send_header("Content-Length", str(len(server.body)))
                self.end_headers()
                self.wfile.write(server.body)

            def log_message(self, *_args):
                return

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_exc):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)

    def url(self, path: str = "/probe") -> str:
        host, port = self.httpd.server_address[:2]
        return f"http://{host}:{port}{path}"


def assert_distribution(vector, n_bins=N_BINS):
    assert isinstance(vector, np.ndarray)
    assert vector.shape == (n_bins,)
    assert np.all(vector >= 0.0)
    assert vector.sum() == pytest.approx(1.0)


# ── Endpoint table ──────────────────────────────────────────────────────────


def test_probe_endpoints_are_public_https_targets():
    assert scraper._PROBE_ENDPOINTS
    for url in scraper._PROBE_ENDPOINTS:
        assert url.startswith("https://")
        assert "localhost" not in url
        assert "127.0.0.1" not in url


def test_probe_endpoints_are_unique():
    assert len(set(scraper._PROBE_ENDPOINTS)) == len(scraper._PROBE_ENDPOINTS)


# ── Single probe ────────────────────────────────────────────────────────────


def test_probe_records_real_telemetry():
    with _ProbeServer(b"0123456789") as server:
        observation = scraper._probe_endpoint(server.url("/get"))

    assert observation["status_code"] == 200
    assert observation["latency_ms"] > 0
    assert observation["is_https"] is False
    assert observation["body_size_bytes"] == 10
    assert observation["header_count"] >= 2
    assert observation["content_type_hash"] == int(
        hashlib.sha256(b"application/json").hexdigest()[:8], 16
    )


def test_probe_marks_https_urls():
    observation = scraper._probe_endpoint("https://127.0.0.1:1/probe")

    assert observation["is_https"] is True
    assert observation["status_code"] == 0


def test_failed_probe_returns_a_zeroed_record():
    observation = scraper._probe_endpoint("http://127.0.0.1:1/probe")

    assert observation["status_code"] == 0
    assert observation["latency_ms"] == 0.0
    assert observation["header_count"] == 0
    assert observation["content_type_hash"] == 0
    assert observation["body_size_bytes"] == 0


# ── Distribution shaping ────────────────────────────────────────────────────


def test_empty_values_give_a_uniform_distribution():
    vector = scraper._build_distribution([])

    assert_distribution(vector)
    assert np.allclose(vector, np.ones(N_BINS) / N_BINS)


def test_values_are_binned_and_normalised():
    vector = scraper._build_distribution([1.0, 2.0, 3.0, 4.0])

    assert_distribution(vector)
    assert np.count_nonzero(vector) <= 4


def test_identical_values_concentrate_in_one_bin():
    vector = scraper._build_distribution([5.0] * 10)

    assert_distribution(vector)
    assert np.count_nonzero(vector) == 1


def test_negative_values_use_their_magnitude():
    negative = scraper._build_distribution([-5.0])
    positive = scraper._build_distribution([5.0])

    assert np.array_equal(negative, positive)


def test_bin_count_is_honoured():
    vector = scraper._build_distribution([1.0, 2.0], n_bins=10)

    assert_distribution(vector, n_bins=10)


def test_all_zero_input_falls_back_to_uniform():
    # A zero peak carries no ordering information, so a uniform reference is
    # returned instead of a degenerate one-hot vector.
    vector = scraper._build_distribution([0.0, 0.0])

    assert_distribution(vector)
    assert np.allclose(vector, np.ones(N_BINS) / N_BINS)


# ── Public entry point ──────────────────────────────────────────────────────


def test_builds_four_distributions_from_live_probes():
    with _ProbeServer() as server:
        d1, d2, d3, d4 = scraper.build_organic_distributions(
            endpoints=[server.url("/a"), server.url("/b"), server.url("/c")]
        )

    for vector in (d1, d2, d3, d4):
        assert_distribution(vector)
    assert len(server.requests) == 3
    # D2 falls back to D1 when no probe used HTTPS.
    assert np.array_equal(d2, d1)
    assert not np.array_equal(d4, d1)


def test_probe_failures_are_skipped_and_logged(caplog):
    import logging

    with _ProbeServer() as server:
        with caplog.at_level(logging.WARNING, logger="engine.kernel.math_engine.organic_baseline_scraper"):
            d1, d2, d3, d4 = scraper.build_organic_distributions(
                endpoints=[server.url("/ok"), "http://127.0.0.1:1/dead"]
            )

    for vector in (d1, d2, d3, d4):
        assert_distribution(vector)
    assert "skipping failed probe" in caplog.text


def test_dirichlet_fallback_when_every_probe_fails(caplog):
    import logging

    with caplog.at_level(logging.WARNING, logger="engine.kernel.math_engine.organic_baseline_scraper"):
        d1, d2, d3, d4 = scraper.build_organic_distributions(
            endpoints=["http://127.0.0.1:1/a", "http://127.0.0.1:1/b"]
        )

    for vector in (d1, d2, d3, d4):
        assert_distribution(vector)
    assert "Dirichlet priors" in caplog.text
    # D4 is a rolled copy of D1 in both code paths.
    assert np.allclose(np.sort(d4), np.sort(d1))


def test_fallback_is_deterministic():
    first = scraper.build_organic_distributions(endpoints=["http://127.0.0.1:1/a"])
    second = scraper.build_organic_distributions(endpoints=["http://127.0.0.1:1/a"])

    for left, right in zip(first, second):
        assert np.allclose(left, right)


def test_custom_bin_count_propagates_to_every_vector():
    with _ProbeServer() as server:
        vectors = scraper.build_organic_distributions(endpoints=[server.url("/a")], n_bins=8)

    for vector in vectors:
        assert_distribution(vector, n_bins=8)


def test_distinct_content_types_spread_across_the_header_distribution():
    with _ProbeServer(content_type="application/json") as json_server, _ProbeServer(
        content_type="text/html"
    ) as html_server, _ProbeServer(content_type="image/png") as png_server:
        _d1, _d2, d3_mixed, _d4 = scraper.build_organic_distributions(
            endpoints=[json_server.url("/a"), html_server.url("/a"), png_server.url("/a")]
        )
        _d1, _d2, d3_uniform, _d4 = scraper.build_organic_distributions(
            endpoints=[json_server.url("/b"), json_server.url("/c")]
        )

    assert_distribution(d3_mixed)
    # Three distinct content types occupy three distinct magnitude bins.
    assert np.count_nonzero(d3_mixed) == 3
    # One content type collapses into a single bin.
    assert np.count_nonzero(d3_uniform) == 1
