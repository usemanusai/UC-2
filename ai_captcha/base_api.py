"""
ai_captcha/base_api.py
======================
Shared JSON-API client for the captcha solving services.

CapSolver, 2Captcha, and AntiCaptcha all expose the same two-call protocol:
``createTask`` returns a ``taskId`` (or a non-zero ``errorId``), and
``getTaskResult`` is polled until it reports ``ready`` with a ``solution``.

The three vendor modules used to carry byte-identical copies of that loop, so a
fix in one never reached the others. The loop lives here once; each vendor keeps
only its endpoint and class name, which is all that actually differs.
"""
from __future__ import annotations

import logging
import time
from typing import Any, Optional

import requests

logger = logging.getLogger(__name__)

#: Default per-request socket budget. Services answer in well under a second;
#: without this a stalled connection blocks the calling worker indefinitely.
DEFAULT_TIMEOUT_SECONDS = 30.0
#: Pause between ``getTaskResult`` polls. The vendors ask for ~2s.
DEFAULT_POLL_INTERVAL_SECONDS = 2.0
#: Upper bound on polls before the attempt is abandoned (30 x 2s = 60s).
DEFAULT_MAX_POLLS = 30
#: Terminal statuses that mean "stop polling, this attempt failed".
_FAILURE_STATUSES = ("failed", "error")


class BaseCaptchaAPI:
    """Protocol-level client shared by every JSON captcha service."""

    #: Service root, without a trailing slash. Set by each vendor subclass.
    base_url: str = ""

    def __init__(
        self,
        api_key: str,
        *,
        timeout: float = DEFAULT_TIMEOUT_SECONDS,
        poll_interval: float = DEFAULT_POLL_INTERVAL_SECONDS,
        max_polls: int = DEFAULT_MAX_POLLS,
        session: Optional[requests.Session] = None,
    ) -> None:
        if timeout <= 0:
            raise ValueError(f"timeout must be positive, got {timeout!r}")
        if poll_interval < 0:
            raise ValueError(f"poll_interval must not be negative, got {poll_interval!r}")
        if max_polls < 1:
            raise ValueError(f"max_polls must be at least 1, got {max_polls!r}")

        self.api_key = api_key
        self.timeout = float(timeout)
        self.poll_interval = float(poll_interval)
        self.max_polls = int(max_polls)
        # A session keeps the TLS handshake warm across the create/poll pair.
        self.session = session or requests.Session()

    # ── Public API ────────────────────────────────────────────────────────────

    def solve(self, task_type: str, **kwargs: Any) -> Optional[str]:
        """
        Create a task and poll for its solution.

        Returns the vendor's ``solution`` payload as-is (a token string, a dict
        of tokens, or a grid answer), or ``None`` when the task could not be
        created, failed, timed out, or the transport broke. Never raises: the
        caller treats ``None`` as "this attempt did not solve".
        """
        task_id = self._create_task(task_type, kwargs)
        if not task_id:
            return None
        return self._await_solution(task_id)

    def close(self) -> None:
        """Release the underlying HTTP session."""
        self.session.close()

    def __enter__(self) -> "BaseCaptchaAPI":
        return self

    def __exit__(self, *_exc: Any) -> None:
        self.close()

    # ── Transport ─────────────────────────────────────────────────────────────

    def _post(self, endpoint: str, payload: dict) -> Optional[dict]:
        """POST JSON and return the decoded body, or ``None`` on any failure."""
        url = f"{self.base_url.rstrip('/')}/{endpoint.lstrip('/')}"
        try:
            response = self.session.post(url, json=payload, timeout=self.timeout)
        except requests.RequestException as exc:
            logger.error("[%s] %s transport error: %s", type(self).__name__, endpoint, exc)
            return None
        if response.status_code != 200:
            logger.error(
                "[%s] %s returned HTTP %s: %s",
                type(self).__name__,
                endpoint,
                response.status_code,
                response.text[:200],
            )
            return None
        try:
            body = response.json()
        except ValueError as exc:
            logger.error("[%s] %s returned non-JSON: %s", type(self).__name__, endpoint, exc)
            return None
        if not isinstance(body, dict):
            logger.error("[%s] %s returned %s, not an object", type(self).__name__, endpoint, type(body).__name__)
            return None
        return body

    # ── Protocol ──────────────────────────────────────────────────────────────

    def _create_task(self, task_type: str, task_kwargs: dict) -> Optional[str]:
        payload = {
            "clientKey": self.api_key,
            "task": {"type": task_type, **task_kwargs},
        }
        body = self._post("createTask", payload)
        if body is None:
            return None
        error_id = body.get("errorId")
        if error_id != 0:
            logger.error(
                "[%s] createTask rejected: errorId=%s errorCode=%s",
                type(self).__name__,
                error_id,
                body.get("errorCode"),
            )
            return None
        task_id = body.get("taskId")
        if not task_id:
            logger.error("[%s] createTask returned no taskId: %s", type(self).__name__, body)
            return None
        return str(task_id)

    def _await_solution(self, task_id: str) -> Optional[str]:
        for attempt in range(1, self.max_polls + 1):
            if self.poll_interval:
                time.sleep(self.poll_interval)
            body = self._post("getTaskResult", {"clientKey": self.api_key, "taskId": task_id})
            if body is None:
                return None
            error_id = body.get("errorId")
            if error_id != 0:
                logger.error(
                    "[%s] getTaskResult rejected for task %s: errorId=%s errorCode=%s",
                    type(self).__name__,
                    task_id,
                    error_id,
                    body.get("errorCode"),
                )
                return None
            status = body.get("status")
            if status == "ready":
                solution = body.get("solution")
                if solution is None:
                    logger.error("[%s] task %s reported ready without a solution", type(self).__name__, task_id)
                return solution
            if status in _FAILURE_STATUSES:
                logger.error("[%s] task %s ended %s: %s", type(self).__name__, task_id, status, body)
                return None
        logger.warning(
            "[%s] task %s still pending after %d poll(s); giving up",
            type(self).__name__,
            task_id,
            self.max_polls,
        )
        return None
