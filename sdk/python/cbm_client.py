"""codebase-memory-mcp Python client (V1.4).

Thin wrapper over the versioned REST surface `/api/v1/*`. Authenticate with a
registered app key (`cbm_app_…`) obtained from the platform admin.

Install:  pip install requests
Usage:
    from cbm_client import CbmClient
    c = CbmClient("http://localhost:9749", "cbm_app_…")
    print(c.list_projects())
    print(c.search("my-graph", query="login handler"))
    for row in c.query("my-graph", "MATCH (f:Function) RETURN f.qualified_name LIMIT 5"):
        print(row)
"""

from __future__ import annotations

import json
from typing import Any, Dict, Iterable, List, Optional

import requests


class CbmError(Exception):
    """Raised when the API returns an error response."""


class CbmClient:
    def __init__(self, base_url: str, api_key: str, *, timeout: float = 30.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.api_key = api_key
        self.timeout = timeout

    # ── internal ────────────────────────────────────────────────────────────
    def _headers(self) -> Dict[str, str]:
        return {"x-api-key": self.api_key, "accept": "application/json"}

    def _unwrap(self, resp: requests.Response) -> Any:
        if resp.status_code == 429:
            raise CbmError(f"rate limited (429); retry after {resp.headers.get('Retry-After', '5')}s")
        try:
            body = resp.json()
        except ValueError:
            raise CbmError(f"non-JSON response ({resp.status_code}): {resp.text[:200]}")
        if resp.status_code >= 400:
            raise CbmError(body.get("error", f"HTTP {resp.status_code}"))
        return body

    def _get(self, path: str, params: Optional[Dict[str, Any]] = None) -> Any:
        return self._unwrap(
            requests.get(f"{self.base_url}{path}", headers=self._headers(), params=params, timeout=self.timeout)
        )

    def _post(self, path: str, payload: Dict[str, Any]) -> Any:
        return self._unwrap(
            requests.post(
                f"{self.base_url}{path}",
                headers={**self._headers(), "content-type": "application/json"},
                data=json.dumps(payload),
                timeout=self.timeout,
            )
        )

    @staticmethod
    def _result(body: Any) -> Any:
        # `/api/v1` wraps tool output as {isError, result}.
        if isinstance(body, dict) and "isError" in body:
            if body.get("isError"):
                raise CbmError(json.dumps(body.get("result")))
            return body.get("result")
        return body

    # ── public API ──────────────────────────────────────────────────────────
    def list_projects(self) -> List[Dict[str, Any]]:
        """Return the projects in this app's range that are indexed."""
        return self._get("/api/v1/projects").get("projects", [])

    def index_status(self, project: str) -> Dict[str, Any]:
        return self._result(self._get(f"/api/v1/projects/{project}/status"))

    def search(
        self,
        project: str,
        *,
        query: Optional[str] = None,
        name_pattern: Optional[str] = None,
        label: Optional[str] = None,
        limit: int = 50,
        offset: int = 0,
    ) -> Any:
        """BM25 (`query`) or regex (`name_pattern`) search. Requires graph:search."""
        params = {"limit": limit, "offset": offset}
        if query:
            params["query"] = query
        if name_pattern:
            params["name_pattern"] = name_pattern
        if label:
            params["label"] = label
        return self._result(self._get(f"/api/v1/projects/{project}/search", params=params))

    def query(self, project: str, cypher: str, *, max_rows: Optional[int] = None) -> Any:
        """Run a Cypher query. Requires graph:query."""
        payload: Dict[str, Any] = {"query": cypher}
        if max_rows is not None:
            payload["max_rows"] = max_rows
        return self._result(self._post(f"/api/v1/projects/{project}/query", payload))

    def layout(self, project: str, *, max_nodes: int = 5000) -> Dict[str, Any]:
        """Return the 3D layout (nodes/edges/total_nodes). Requires graph:read."""
        return self._get(f"/api/v1/projects/{project}/layout", params={"max_nodes": max_nodes})
