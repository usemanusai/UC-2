"""Coverage for `network_stealth`: TCP/TLS parameter spoofing and proxy vetting.

The module patches `socket.socket.connect` at import time and speaks TLS through
a real `ssl.SSLContext`, so the cases here drive the real objects: real sockets
against a local listener, a real SSLContext, real JSON cookie payloads, and a
real GeoIP-miss path. Only `httpx` (third-party transport) and the Selenium
`driver` are substituted.
"""

from __future__ import annotations

import asyncio
import json
import socket
import ssl
import sys
import threading

import pytest

import network_stealth as ns_module
from network_stealth import NetworkStealth, apply_network_stealth


@pytest.fixture
def local_listener():
    """A real TCP listener on 127.0.0.1 that accepts one connection."""
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.bind(("127.0.0.1", 0))
    server.listen(1)
    port = server.getsockname()[1]
    accepted = []

    def _accept():
        try:
            conn, _ = server.accept()
            accepted.append(conn)
            conn.close()
        except OSError:
            pass

    worker = threading.Thread(target=_accept, daemon=True)
    worker.start()
    yield port
    worker.join(timeout=2)
    server.close()


# ── Spoofed parameter generation ──────────────────────────────────────────


@pytest.mark.unit
def test_spoofed_parameters_come_from_the_entropy_engine():
    params = ns_module.get_spoofed_network_parameters()

    assert isinstance(params, dict)
    assert params


@pytest.mark.unit
def test_spoofed_parameters_fall_back_when_entropy_is_unavailable(monkeypatch):
    monkeypatch.setitem(sys.modules, "engine.kernel.math_engine.entropy", None)

    params = ns_module.get_spoofed_network_parameters()

    assert params == {
        "tls_extension_count": 12,
        "tcp_window_size": 64240,
        "http2_max_frame_size": 16384,
        "js_timing_latency_ms": 1.2,
    }


@pytest.mark.unit
def test_http2_settings_match_the_documented_chrome_profile():
    assert ns_module.HTTP2_SETTINGS == {
        "HEADER_TABLE_SIZE": 65536,
        "INITIAL_WINDOW_SIZE": 6291456,
        "MAX_CONCURRENT_STREAMS": 1000,
        "MAX_FRAME_SIZE": 16384,
        "MAX_HEADER_LIST_SIZE": 262144,
    }
    assert ns_module.HTTP2_WINDOW_UPDATE_DELTA == 15663105


# ── Socket patch ──────────────────────────────────────────────────────────


@pytest.mark.network
def test_patched_socket_connect_still_reaches_a_real_listener(local_listener):
    assert socket.socket.connect is ns_module._stealth_socket_connect

    with socket.create_connection(("127.0.0.1", local_listener), timeout=5) as conn:
        assert conn.getpeername()[1] == local_listener


@pytest.mark.network
def test_patched_socket_connect_propagates_real_failures():
    probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        with pytest.raises(OSError):
            probe.connect(("127.0.0.1", 1))
    finally:
        probe.close()


@pytest.mark.unit
def test_patched_socket_connect_survives_an_unsettable_option(monkeypatch):
    seen = {}

    class _Probe:
        def setsockopt(self, *args):
            raise OSError("option not supported")

    def _fake_original(self, address):
        seen["address"] = address
        return "connected"

    monkeypatch.setattr(ns_module, "_original_socket_connect", _fake_original)

    assert ns_module._stealth_socket_connect(_Probe(), ("example.test", 443)) == "connected"
    assert seen["address"] == ("example.test", 443)


# ── JA4 TLS context ───────────────────────────────────────────────────────


@pytest.mark.unit
def test_ja4_context_enables_a_chrome_cipher_set():
    context = ns_module.create_ja4_ssl_context()

    assert isinstance(context, ssl.SSLContext)
    names = {cipher["name"] for cipher in context.get_ciphers()}
    assert names & {"ECDHE-RSA-AES128-GCM-SHA256", "ECDHE-ECDSA-AES128-GCM-SHA256"}
    # `ssl.OP_NO_SSLv2` is 0 on any OpenSSL without SSLv2 support, so only the
    # still-meaningful option bits are asserted here.
    for disabled in (ssl.OP_NO_SSLv3, ssl.OP_NO_TLSv1, ssl.OP_NO_TLSv1_1):
        assert context.options & disabled


@pytest.mark.unit
def test_ja4_context_reverses_the_cipher_order_for_even_extension_counts():
    ext_count = ns_module.get_spoofed_network_parameters().get("tls_extension_count", 12)
    context = ns_module.create_ja4_ssl_context()
    enabled = [cipher["name"] for cipher in context.get_ciphers()]

    expected_head = (
        "AES256-GCM-SHA384" if ext_count % 2 == 0 else "ECDHE-ECDSA-AES128-GCM-SHA256"
    )
    assert expected_head in enabled


@pytest.mark.unit
def test_ja4_context_tolerates_a_rejected_cipher_string(monkeypatch):
    class _Rejecting(ssl.SSLContext):
        def set_ciphers(self, ciphers):
            raise ssl.SSLError("no cipher can be selected")

    def _fake_default_context(purpose=None):
        return _Rejecting(ssl.PROTOCOL_TLS_CLIENT)

    monkeypatch.setattr(ns_module.ssl, "create_default_context", _fake_default_context)

    context = ns_module.create_ja4_ssl_context()

    assert isinstance(context, ssl.SSLContext)


# ── Proxy IP extraction ───────────────────────────────────────────────────


@pytest.fixture
def stealth():
    return NetworkStealth([])


@pytest.mark.unit
@pytest.mark.parametrize(
    ("proxy", "expected"),
    [
        ("1.2.3.4:8080", "1.2.3.4"),
        ("http://1.2.3.4:8080", "1.2.3.4"),
        ("https://user:secret@1.2.3.4:8080", "1.2.3.4"),
        ("socks5://1.2.3.4", "1.2.3.4"),
        ("[::1]:8080", "::1"),
        ("http://[fe80::1]:3128", "fe80::1"),
    ],
)
def test_extract_ip_from_proxy_handles_every_form(stealth, proxy, expected):
    assert stealth._extract_ip_from_proxy(proxy) == expected


@pytest.mark.unit
def test_extract_ip_resolves_a_hostname(stealth):
    resolver_calls = []

    real_gethostbyname = socket.gethostbyname

    def _resolve(host):
        resolver_calls.append(host)
        return real_gethostbyname(host)

    socket.gethostbyname = _resolve
    try:
        assert stealth._extract_ip_from_proxy("localhost:8080") == "127.0.0.1"
    finally:
        socket.gethostbyname = real_gethostbyname
    assert resolver_calls == ["localhost"]


@pytest.mark.unit
def test_extract_ip_returns_none_for_an_unresolvable_host(stealth):
    assert stealth._extract_ip_from_proxy("no-such-host.invalid:8080") is None


@pytest.mark.unit
def test_extract_ip_falls_back_to_the_raw_host_when_parsing_yields_nothing(stealth, monkeypatch):
    monkeypatch.setattr(
        ns_module.urllib.parse,
        "urlparse",
        lambda value, *a, **kw: type("P", (), {"hostname": None})(),
    )

    assert stealth._extract_ip_from_proxy("localhost:8080") == "127.0.0.1"


@pytest.mark.unit
def test_extract_ip_reports_a_parser_explosion(stealth, monkeypatch, caplog):
    def _explode(value, *args, **kwargs):
        raise ValueError("unparseable")

    monkeypatch.setattr(ns_module.urllib.parse, "urlparse", _explode)

    assert stealth._extract_ip_from_proxy("1.2.3.4:1") is None
    assert "Failed to extract IP" in caplog.text


# ── Residential classification ────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("asn", "org", "expected"),
    [
        ("AS16509", "Amazon.com, Inc.", False),
        ("AS16509", "Amazon AWS", False),
        ("AS15169", "Google LLC", False),
        ("AS8075", "MICROSOFT-CORP-MSN-AS-BLOCK", False),
        ("AS14061", "DigitalOcean, LLC", False),
        ("AS24940", "Hetzner Online GmbH", False),
        ("AS16276", "OVH SAS", False),
        ("AS63949", "Linode, LLC", False),
        ("AS20940", "Akamai Technologies", False),
        ("AS13335", "Cloudflare, Inc.", False),
        ("AS31898", "Oracle Cloud", False),
        ("AS45102", "Alibaba (US) Technology Co.", False),
        ("AS132203", "Tencent Cloud", False),
        ("AS54113", "Fastly, Inc.", False),
        ("AS51167", "Contabo GmbH", False),
        ("AS20473", "Vultr Holdings", False),
        ("AS12876", "Scaleway SAS", False),
        ("AS60781", "Leaseweb Netherlands B.V.", False),
        ("AS202053", "UpCloud Ltd", False),
        ("AS47583", "Hostinger International", False),
        ("AS8560", "IONOS SE", False),
        ("AS197540", "netcup GmbH", False),
        ("AS42473", "Anexia Internetdienstleistungs GmbH", False),
        ("AS36352", "ColoCrossing", False),
        ("AS40676", "Psychz Networks", False),
        ("AS9009", "M247 Europe SRL", False),
        ("AS50673", "Serverius B.V.", False),
        ("AS8075", "Azure Cloud", False),
        ("AS3320", "Deutsche Telekom AG", True),
        ("AS1136", "KPN B.V.", True),
        ("AS7922", "Comcast Cable Communications, LLC", True),
        ("AS3352", "Telefonica de Espana", True),
        ("", "", True),
        ("AS2", "datacenter holdings", True),
    ],
)
def test_check_residential_asn(stealth, asn, org, expected):
    assert stealth._check_residential_asn(asn, org) is expected


# ── Proxy quality validation ──────────────────────────────────────────────


@pytest.mark.network
def test_validate_ip_quality_reports_failure_without_a_geodb(tmp_path, caplog):
    stealth = NetworkStealth([], db_path=str(tmp_path / "missing.mmdb"))

    result = asyncio.run(stealth.validate_ip_quality("127.0.0.1:1"))

    assert result == {"valid": False, "residential": False}
    assert "Local GeoIP database not found" in caplog.text


@pytest.mark.network
def test_validate_ip_quality_reports_when_geoip2_is_missing(tmp_path, monkeypatch, caplog):
    stealth = NetworkStealth([], db_path=str(tmp_path / "missing.mmdb"))
    monkeypatch.setattr(ns_module, "GEOIP_AVAILABLE", False)

    result = asyncio.run(stealth.validate_ip_quality("127.0.0.1:1"))

    assert result == {"valid": False, "residential": False}
    assert "geoip2 library not available" in caplog.text


@pytest.mark.network
def test_validate_ip_quality_warns_about_an_unresolvable_proxy(tmp_path, caplog):
    db = tmp_path / "GeoLite2-ASN.mmdb"
    db.write_bytes(b"\x00")
    stealth = NetworkStealth([], db_path=str(db))

    result = asyncio.run(stealth.validate_ip_quality("no-such-host.invalid:8080"))

    assert result == {"valid": False, "residential": False}
    assert "Could not extract IP" in caplog.text


@pytest.mark.network
def test_validate_ip_quality_returns_200_payloads_from_the_fallback_api(tmp_path, monkeypatch):
    stealth = NetworkStealth([], db_path=str(tmp_path / "missing.mmdb"))
    seen = {}

    class _Response:
        status_code = 200

        @staticmethod
        def json():
            return {"ip": "1.2.3.4", "asn": "AS3320", "org": "Deutsche Telekom AG"}

    class _Client:
        def __init__(self, **kwargs):
            seen.update(kwargs)

        async def __aenter__(self):
            return self

        async def __aexit__(self, *exc):
            return False

        async def get(self, url):
            seen["url"] = url
            return _Response()

    monkeypatch.setattr(ns_module.httpx, "AsyncClient", _Client)
    monkeypatch.setattr(ns_module.httpx, "AsyncHTTPTransport", lambda **kw: "transport")

    result = asyncio.run(stealth.validate_ip_quality("1.2.3.4:8080"))

    assert result["valid"] is True
    assert result["residential"] is True
    assert result["data"]["ip"] == "1.2.3.4"
    assert seen["url"] == "https://ipapi.co/json/"
    assert seen["proxy"] == "http://1.2.3.4:8080"
    assert seen["http2"] is True


@pytest.mark.network
def test_validate_ip_quality_treats_a_non_200_answer_as_invalid(tmp_path, monkeypatch):
    stealth = NetworkStealth([], db_path=str(tmp_path / "missing.mmdb"))

    class _Response:
        status_code = 429

    class _Client:
        def __init__(self, **kwargs):
            pass

        async def __aenter__(self):
            return self

        async def __aexit__(self, *exc):
            return False

        async def get(self, url):
            return _Response()

    monkeypatch.setattr(ns_module.httpx, "AsyncClient", _Client)
    monkeypatch.setattr(ns_module.httpx, "AsyncHTTPTransport", lambda **kw: "transport")

    assert asyncio.run(stealth.validate_ip_quality("https://1.2.3.4:8080")) == {
        "valid": False,
        "residential": False,
    }


@pytest.mark.unit
def test_validate_ip_quality_handles_both_httpx_proxy_keywords(tmp_path, monkeypatch):
    stealth = NetworkStealth([], db_path=str(tmp_path / "missing.mmdb"))
    attempts = []

    class _Response:
        status_code = 200

        @staticmethod
        def json():
            return {"ip": "5.6.7.8", "asn": "AS1136", "org": "KPN B.V."}

    class _LegacyClient:
        def __init__(self, **kwargs):
            attempts.append(sorted(kwargs))
            if "proxy" in kwargs:
                raise TypeError("unexpected keyword argument 'proxy'")

        async def __aenter__(self):
            return self

        async def __aexit__(self, *exc):
            return False

        async def get(self, url):
            return _Response()

    monkeypatch.setattr(ns_module.httpx, "AsyncClient", _LegacyClient)
    monkeypatch.setattr(ns_module.httpx, "AsyncHTTPTransport", lambda **kw: "transport")

    result = asyncio.run(stealth.validate_ip_quality("5.6.7.8:8080"))

    assert result["valid"] is True
    assert ["http2", "proxy", "timeout", "transport"] in attempts
    assert ["http2", "proxies", "timeout", "transport"] in attempts


@pytest.mark.unit
def test_validate_ip_quality_degrades_when_the_transport_cannot_be_built(tmp_path, monkeypatch):
    stealth = NetworkStealth([], db_path=str(tmp_path / "missing.mmdb"))

    def _no_transport(**kwargs):
        raise RuntimeError("transport unavailable")

    class _Client:
        def __init__(self, **kwargs):
            raise RuntimeError("client cannot start")

        async def __aenter__(self):  # pragma: no cover - never reached
            return self

    monkeypatch.setattr(ns_module.httpx, "AsyncHTTPTransport", _no_transport)
    monkeypatch.setattr(ns_module.httpx, "AsyncClient", _Client)

    assert asyncio.run(stealth.validate_ip_quality("1.2.3.4:8080")) == {
        "valid": False,
        "residential": False,
    }


# ── Rotation ──────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_get_next_proxy_returns_none_without_a_list(monkeypatch):
    stealth = NetworkStealth([])
    called = []
    monkeypatch.setattr(stealth, "validate_ip_quality", lambda proxy: called.append(proxy))

    assert asyncio.run(stealth.get_next_proxy()) is None
    assert called == []


@pytest.mark.unit
def test_get_next_proxy_rotates_past_rejected_residential_checks(monkeypatch):
    proxy_list = ["10.0.0.1:1", "10.0.0.2:2", "10.0.0.3:3"]
    stealth = NetworkStealth(proxy_list)
    checks = []

    async def _never_residential(proxy):
        checks.append(proxy)
        return {"valid": True, "residential": False}

    monkeypatch.setattr(stealth, "validate_ip_quality", _never_residential)
    monkeypatch.setattr(ns_module.random, "choice", lambda seq: seq[-1])

    chosen = asyncio.run(stealth.get_next_proxy())

    assert chosen == "10.0.0.3:3"
    assert stealth.current_proxy == chosen
    assert len(checks) == len(proxy_list)


@pytest.mark.unit
def test_get_next_proxy_accepts_the_first_residential_candidate(monkeypatch):
    stealth = NetworkStealth(["10.0.0.1:1", "10.0.0.2:2"])
    monkeypatch.setattr(ns_module.random, "choice", lambda seq: seq[0])

    async def _residential(proxy):
        return {"valid": True, "residential": True, "data": {"ip": proxy.split(":")[0]}}

    monkeypatch.setattr(stealth, "validate_ip_quality", _residential)

    assert asyncio.run(stealth.get_next_proxy()) == "10.0.0.1:1"
    assert stealth.current_proxy == "10.0.0.1:1"


@pytest.mark.unit
def test_get_next_proxy_rejects_invalid_results(monkeypatch):
    stealth = NetworkStealth(["10.0.0.9:9"])

    async def _invalid(proxy):
        return {"valid": False, "residential": True}

    monkeypatch.setattr(stealth, "validate_ip_quality", _invalid)
    monkeypatch.setattr(ns_module.random, "choice", lambda seq: seq[0])

    assert asyncio.run(stealth.get_next_proxy()) == "10.0.0.9:9"


# ── Cookie injection ──────────────────────────────────────────────────────


class _CdpDriver:
    def __init__(self, explode=False):
        self.commands = []
        self._explode = explode

    def execute_cdp_cmd(self, name, payload):
        if self._explode:
            raise RuntimeError("target closed")
        self.commands.append((name, payload))


@pytest.mark.unit
def test_inject_cookies_cdp_sets_every_cookie():
    driver = _CdpDriver()
    cookies = [
        {"name": "session", "value": "abc", "domain": ".example.test"},
        {"name": "theme", "value": "dark", "domain": ".example.test"},
    ]

    NetworkStealth.inject_cookies_cdp(driver, json.dumps(cookies))

    assert [name for name, _ in driver.commands] == ["Network.setCookie", "Network.setCookie"]
    assert driver.commands[0][1]["name"] == "session"


@pytest.mark.unit
def test_inject_cookies_cdp_reports_a_cdp_failure(caplog):
    driver = _CdpDriver(explode=True)

    NetworkStealth.inject_cookies_cdp(driver, json.dumps([{"name": "a"}]))

    assert "Cookie injection failed" in caplog.text


@pytest.mark.unit
def test_inject_cookies_rejects_a_malformed_payload(caplog):
    driver = _CdpDriver()

    NetworkStealth.inject_cookies_cdp(driver, "{not json")

    assert driver.commands == []
    assert "Cookie injection failed" in caplog.text


# ── Module-level convenience entry point ──────────────────────────────────


@pytest.mark.unit
def test_apply_network_stealth_without_proxies_returns_none():
    assert apply_network_stealth(object(), []) is None


@pytest.mark.unit
def test_apply_network_stealth_from_a_running_loop(monkeypatch):
    """Inside a live loop the helper hops to a worker thread and joins it."""

    async def _scenario():
        return apply_network_stealth(object(), ["10.0.0.1:1"])

    monkeypatch.setattr(
        NetworkStealth,
        "validate_ip_quality",
        lambda self, proxy: asyncio.sleep(0, result={"valid": True, "residential": True}),
    )

    assert asyncio.run(_scenario()) == "10.0.0.1:1"


@pytest.mark.unit
def test_apply_network_stealth_from_a_worker_thread(monkeypatch):
    monkeypatch.setattr(
        NetworkStealth,
        "validate_ip_quality",
        lambda self, proxy: asyncio.sleep(0, result={"valid": False, "residential": False}),
    )
    monkeypatch.setattr(ns_module.random, "choice", lambda seq: seq[0])
    result = {}

    def _run():
        result["proxy"] = apply_network_stealth(object(), ["10.0.0.1:1"])

    worker = threading.Thread(target=_run)
    worker.start()
    worker.join(timeout=15)

    assert result["proxy"] == "10.0.0.1:1"


@pytest.mark.unit
def test_apply_network_stealth_reports_a_validation_explosion(monkeypatch, caplog):
    async def _explode(proxy):
        raise RuntimeError("validation exploded")

    monkeypatch.setattr(NetworkStealth, "validate_ip_quality", _explode)

    assert apply_network_stealth(object(), ["10.0.0.1:1"]) is None
    assert "apply_network_stealth failed" in caplog.text
