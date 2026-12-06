#!/usr/bin/env python3
"""Shared support library for the LIBUI task-50 real-server verification.

Contains the evidence/assertion helpers, the minimal HTTP client with per-
identity session cookie + CSRF token, the server lifecycle manager and small
domain helpers used by `verify_api.py`. Kept as a separate module so every
verification file stays under the task's 800-LOC ceiling.
"""

import hashlib
import http.client
import json
import os
import re
import shutil
import signal
import subprocess
import time
import urllib.parse

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DEFAULT_ROOT = os.path.join(REPO, ".nix-state", "libui", "verify")
ADMIN_PASSWORD = "libui-admin-password"
READER_PASSWORD = "libui-reader-password"

RESULTS = []
HTTP_CALLS = []
CURRENT_GROUP = {"id": "boot"}
ARTIFACTS = os.path.join(DEFAULT_ROOT, "artifacts")

RESULTS = []
HTTP_CALLS = []
CURRENT_GROUP = {"id": "boot"}


# ---------------------------------------------------------------------------
# Evidence helpers
# ---------------------------------------------------------------------------
def set_group(group_id):
    CURRENT_GROUP["id"] = group_id


def check(name, ok, evidence=None, kind="check"):
    entry = {
        "group": CURRENT_GROUP["id"],
        "name": name,
        "pass": bool(ok),
        "evidence": evidence,
        "kind": kind,
    }
    RESULTS.append(entry)
    status = "PASS" if ok else "FAIL"
    detail = "" if evidence is None else f"  {json.dumps(evidence, ensure_ascii=False)[:900]}"
    print(f"{status}  [{entry['group']}] {name}{detail}", flush=True)
    return ok


def save_json(name, payload):
    path = os.path.join(ARTIFACTS, name)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(payload, handle, indent=2, ensure_ascii=False, default=str)
        handle.write("\n")
    return path


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


# ---------------------------------------------------------------------------
# Minimal HTTP client (session cookie + CSRF token per identity)
# ---------------------------------------------------------------------------
class Resp:
    def __init__(self, status, headers, raw):
        self.status = status
        self.headers = headers
        self.raw = raw
        self.text = raw.decode("utf-8", "replace")
        self.json = None
        content_type = ""
        for key, value in headers:
            if key.lower() == "content-type":
                content_type = value.lower()
                break
        if "application/json" in content_type and raw:
            try:
                self.json = json.loads(raw)
            except ValueError:
                self.json = None

    def header(self, name):
        for key, value in self.headers:
            if key.lower() == name.lower():
                return value
        return None

    def error_code(self):
        if isinstance(self.json, dict):
            return (self.json.get("error") or {}).get("code")
        return None

    def short(self):
        body = self.json if self.json is not None else f"<{len(self.raw)} bytes>"
        text = json.dumps(body, ensure_ascii=False) if not isinstance(body, str) else body
        return {"status": self.status, "body": text[:800]}


class Client:
    """One account identity: keeps its session cookie and CSRF token."""

    def __init__(self, origin, label):
        parsed = urllib.parse.urlparse(origin)
        self.origin = origin
        self.host = parsed.hostname
        self.port = parsed.port
        self.label = label
        self.cookie = None
        self.csrf = None

    def send(self, method, path, body=None, *, origin=True, csrf=True, cookie=True,
             headers=None, timeout=120, binary_save=None):
        params = None
        payload = None
        if body is not None and method in ("GET", "HEAD"):
            params = body
        elif body is not None:
            payload = json.dumps(body).encode()
        all_headers = {"Accept": "application/json"}
        if payload is not None:
            all_headers["Content-Type"] = "application/json"
        use_cookie = self.cookie if cookie is True else (cookie or None)
        if use_cookie:
            all_headers["Cookie"] = use_cookie
        if method not in ("GET", "HEAD"):
            if origin is True:
                all_headers["Origin"] = self.origin
            elif origin:
                all_headers["Origin"] = origin
            if csrf is True and self.csrf is not None:
                all_headers["X-Luthesca-CSRF"] = self.csrf
            elif isinstance(csrf, str):
                all_headers["X-Luthesca-CSRF"] = csrf
        if headers:
            all_headers.update(headers)
        target = path
        if params:
            pairs = urllib.parse.urlencode({k: v for k, v in params.items() if v is not None})
            target += ("&" if "?" in target else "?") + pairs
        connection = http.client.HTTPConnection(self.host, self.port, timeout=timeout)
        try:
            connection.request(method, target, body=payload, headers=all_headers)
            response = connection.getresponse()
            raw = response.read()
            headers_list = response.getheaders()
            status = response.status
        finally:
            connection.close()
        result = Resp(status, headers_list, raw)
        entry = {
            "client": self.label,
            "method": method,
            "path": target,
            "status": status,
        }
        if result.json is not None:
            entry["json"] = result.json
            if len(json.dumps(entry["json"])) > 4000:
                entry["json"] = {"truncated": True}
        elif raw:
            entry["body"] = {"bytes": len(raw), "sha256": sha256_bytes(raw),
                             "content_type": result.header("content-type")}
        HTTP_CALLS.append(entry)
        if binary_save:
            with open(os.path.join(ARTIFACTS, binary_save), "wb") as handle:
                handle.write(raw)
        set_cookie = result.header("set-cookie")
        if set_cookie:
            match = re.search(r"luthesca_session=([0-9a-f]{16,})", set_cookie)
            if match:
                self.cookie = f"luthesca_session={match.group(1)}"
        return result

    def get(self, path, **kwargs):
        return self.send("GET", path, **kwargs)

    def login(self, username, password):
        self.cookie = None
        self.csrf = None
        response = self.send("POST", "/api/v1/auth/login",
                             {"username": username, "password": password},
                             csrf=False, cookie=False)
        if response.status == 200 and isinstance(response.json, dict):
            self.csrf = response.json.get("csrf_token")
            if not self.cookie:
                match = re.search(r"luthesca_session=[0-9a-f]+",
                                  response.header("set-cookie") or "")
                if match:
                    self.cookie = match.group(0)
        return response


# ---------------------------------------------------------------------------
# Server lifecycle
# ---------------------------------------------------------------------------
class Server:
    def __init__(self, binary, config_path, log_path):
        self.binary = binary
        self.config_path = config_path
        self.log_path = log_path
        self.process = None
        self.log_handle = None
        self.starts = 0

    def start(self, origin, timeout=60):
        self.starts += 1
        self.log_handle = open(self.log_path, "a", encoding="utf-8")
        self.log_handle.write(f"\n=== start #{self.starts} ===\n")
        self.log_handle.flush()
        self.process = subprocess.Popen(
            [self.binary, "--config", self.config_path],
            stdout=self.log_handle,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        deadline = time.time() + timeout
        client = Client(origin, "health")
        while time.time() < deadline:
            if self.process.poll() is not None:
                raise RuntimeError(
                    f"server exited during boot with code {self.process.returncode}; "
                    f"see {self.log_path}")
            try:
                response = client.get("/health", timeout=3)
                if response.status == 200:
                    return {"status": response.status, "body": response.text.strip()}
            except OSError:
                pass
            time.sleep(0.15)
        raise RuntimeError(f"server did not become healthy in {timeout}s")

    def alive(self):
        return self.process is not None and self.process.poll() is None

    def stop(self, sig=signal.SIGTERM, timeout=40):
        if self.process is None:
            return None
        elapsed = time.time()
        self.process.send_signal(sig)
        try:
            code = self.process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.process.kill()
            code = self.process.wait(timeout=10)
            code = f"TIMEOUT(killed, {code})"
        elapsed = time.time() - elapsed
        if self.log_handle:
            self.log_handle.write(f"=== stop {sig.name}: exit={code} in {elapsed:.2f}s ===\n")
            self.log_handle.flush()
        self.process = None
        return {"signal": sig.name, "exit_code": code, "seconds": round(elapsed, 3)}


# ---------------------------------------------------------------------------
# Small domain helpers
# ---------------------------------------------------------------------------
def admin_libraries(admin):
    response = admin.get("/api/v1/admin/libraries")
    return response


def find_library(response, library_id):
    return find_library_json(response.json, library_id)


def find_library_json(listing, library_id):
    if not isinstance(listing, dict):
        return None
    for library in listing.get("libraries", []):
        if library.get("id") == library_id:
            return library
    return None


def trigger_scan(admin, library_id=None, timeout=90):
    payload = {} if library_id is None else {"library_id": library_id}
    deadline = time.time() + timeout
    attempts = 0
    last = None
    while time.time() < deadline:
        attempts += 1
        last = admin.send("POST", "/api/v1/admin/scan", payload)
        if last.status != 409:  # 409 = another scan already running
            return last, attempts
        time.sleep(0.3)
    return last, attempts


def wait_library(admin, library_id, predicate, timeout=120, label=""):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        response = admin_libraries(admin)
        last = find_library(response, library_id)
        if last is not None and predicate(last):
            return last
        time.sleep(0.2)
    raise AssertionError(f"timed out waiting for library {library_id} {label}: {last}")


def manifest_works(admin, library_id=None):
    path = "/api/v1/works?limit=500"
    if library_id:
        path += "&library_id=" + urllib.parse.quote(library_id)
    response = admin.get(path)
    if response.status != 200 or not isinstance(response.json, dict):
        return None, response
    return response.json.get("items", []), response


def page_bytes(client, work_id, index):
    return client.get(f"/api/v1/works/{work_id}/pages/{index}")



def tamper_library_db(state, statements):
    """Run SQL against the stopped server's library.db and report rows."""
    import sqlite3
    db_path = os.path.join(state["fixtures"]["data_dir"], "library.db")
    connection = sqlite3.connect(db_path)
    try:
        cursor = connection.cursor()
        for statement in statements:
            cursor.execute(statement)
        connection.commit()
        cursor.execute("SELECT id, name, media_type, paths_json, enabled "
                       "FROM library_roots WHERE id='configured-shelf'")
        row = cursor.fetchone()
    finally:
        connection.close()
    configured_row = None
    if row:
        configured_row = {"id": row[0], "name": row[1], "media_type": row[2],
                          "enabled": row[4]}
    return {"db": db_path, "configured_row": configured_row}

def reset_instance(root):
    for name in ("data", "cache", "covers"):
        target = os.path.join(root, name)
        if os.path.isdir(target):
            shutil.rmtree(target)
        os.makedirs(target, exist_ok=True)
