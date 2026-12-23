# API access and capabilities

Luthesca exposes its catalog, media, reading state, metadata, and
administration through the existing `/api/v1` HTTP API. Third-party clients
authenticate with per-account **Bearer API keys** instead of a browser session.

An API key belongs to one account and has no permissions of its own beyond its
scopes: every request re-checks the owning account's **current role, active
flag, and library ACL**. Demoting, deactivating, or revoking library access
from an account therefore changes what its keys can see on the next request.

This page covers:

- creating and using API keys;
- every scope and the route families it unlocks;
- policy, expiry, rotation, revocation, and rate limits;
- endpoint reference and examples;
- what is deliberately **not** available to API keys.

## What the API covers

| Area | Capabilities |
| --- | --- |
| Client discovery | Key introspection, permitted libraries, account profile, effective rate limit |
| Catalog | Works, work details, libraries, hybrid search, series index and series detail |
| Media | Covers, page manifests, pages, page text, chapters, EPUB resources, raw files, series covers |
| Reading state | Reading progress (get/list/update/clear), preferences, history and continue-reading |
| Personal library state | Likes, position bookmarks, in-reader bookmarks, annotations/highlights, collections |
| Live updates | Server-Sent Events stream for scan, checkpoint, translation and other runtime notices |
| AO3 integration | Cached AO3 works, live search, sessions, comments, kudos, subscriptions, bookmarks, authoring, translation |
| Administration | Accounts, library roots, scans, diagnostics, metadata matching/review, AO3/metadata configuration, API policy and key oversight |

The API is JSON over HTTP. Use HTTPS when the server is reachable beyond
loopback. No CORS allowlist is enabled by default: this surface is intended for
native apps, CLI tools, and server-side integrations that can set request
headers, not for embedding credentials in browser pages.

## Quick start

1. Sign in to the web UI and open **Settings → API access**.
2. Create a key with a name, scopes, and optional expiry. The plaintext token
   is shown **once**, in a dialog. Copy it then.
3. Send it on every API request:

```sh
export LUTHESCA_URL="http://127.0.0.1:8088"
export LUTHESCA_TOKEN="$(cat ~/.config/my-client/luthesca-token)"

curl -sS "$LUTHESCA_URL/api/v1/client/me" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN"
```

The same page shows the account's keys, their public prefixes, scopes, creation
and last-used times, expiry, and active/revoked state. It supports rotation and
revocation. Instance policy and all-account key oversight live in
**Admin → API**.

## Authentication

### Key format and storage

Generated tokens have the form:

```text
ltc_<8 hex prefix>_<64 hex secret>
```

Only the public prefix (`ltc_<8 hex>`) is displayed after creation. The server
stores a pepper-derived HMAC-SHA256 hash of the full token, never the plaintext.
The plaintext is returned only by the create and rotate responses.

A Bearer key is accepted only when all of the following hold:

- the instance API policy has `enabled = true`;
- the token has the expected shape and matches a stored hash;
- the key is not revoked and is not expired (`expires_at` is absent or in the
  future);
- the owning account is active;
- the route is classified for API keys and the key carries the required scope;
- any administrator-only route also sees an account whose current role is
  `admin`;
- the per-key and per-IP rate limits admit the request.

### Request rules

- Send `Authorization: Bearer <token>`. The scheme is case-insensitive; the
  token is case-sensitive.
- Bearer requests do **not** need the browser CSRF header or `Origin` /
  `Sec-Fetch-Site` fetch-metadata headers.
- A request that carries **both** an `Authorization` header and a session
  cookie is rejected with `400 invalid_request` (even if the cookie is stale).
  Do not send browser cookies alongside a Bearer token.
- Browser session requests keep the existing cookie + `X-Luthesca-CSRF` +
  same-origin protections unchanged. `POST /api/v1/auth/login` is the one
  cookie-bearing mutation that does not require the per-session CSRF token
  (it still passes the `Origin`/`Sec-Fetch-Site` guard), so a tab holding a
  stale or other-account session cookie can sign in or switch accounts.
- Some endpoints are browser-session-only. Bearer requests to `/api/v1/auth/*`,
  `/api/v1/setup`, `/api/v1/auth/register`, and `/api/v1/api-keys*` are
  rejected with `403 forbidden`. Use a browser session to log in or manage
  keys.
- Unknown or unclassified paths are denied for API keys (fail-closed).

### Client introspection

`GET /api/v1/client/me` accepts any valid API key (no named scope) or a
browser session. With a key it returns the account profile, permitted
libraries, key metadata, effective rate limit, and server version. It never
returns a CSRF token. With a browser session, `auth.type` is `session`,
`auth.key` is `null`, and `rate_limit` is `null`.

```json
{
  "account": {
    "id": "…",
    "username": "reader",
    "display_name": "Reader",
    "role": "user",
    "prefs": {}
  },
  "auth": {
    "type": "api_key",
    "key": {
      "id": "…",
      "name": "Kobo sync",
      "prefix": "ltc_1a2b3c4d",
      "scopes": ["catalog:read", "progress:read", "progress:write"]
    },
    "scopes": ["catalog:read", "progress:read", "progress:write"]
  },
  "libraries": [
    {
      "id": "manga",
      "name": "Manga",
      "media_type": "manga"
    }
  ],
  "rate_limit": {
    "requests_per_minute": 120
  },
  "version": "0.1.4"
}
```

## Scopes

A key is created with a non-empty list of known scopes. Duplicates are removed
while preserving order. Unknown scopes return `400 invalid_request`.
Administrator scopes (`admin:read`, `admin:write`) can only be granted to an
account whose role is `admin`; otherwise creation returns `403 forbidden`.

Scopes are ad hoc per capability. The owning account's live library ACL is
always applied on top of them, so a key with `catalog:read` still cannot read a
library the account has no `can_read` grant for (administrators bypass the
library ACL).

| Scope | Label | Capabilities |
| --- | --- | --- |
| `catalog:read` | Catalog read | Libraries, works, work details, search, series |
| `media:read` | Media read | Covers, chapters, pages, page text, manifests, neighbors, raw files, EPUB resources |
| `likes:read` | Likes read | Like status and liked-work list |
| `likes:write` | Likes write | Like and unlike works |
| `progress:read` | Progress read | One work's progress and recent progress list |
| `progress:write` | Progress write | Update or clear reading progress |
| `bookmarks:read` | Bookmarks read | Position bookmarks and in-reader bookmarks |
| `bookmarks:write` | Bookmarks write | Create/delete bookmarks and reader bookmarks |
| `annotations:read` | Annotations read | List highlights and notes |
| `annotations:write` | Annotations write | Create, edit and delete annotations |
| `collections:read` | Collections read | List collections and view collection items |
| `collections:write` | Collections write | Create, edit, reorder and delete collections |
| `history:read` | History read | Reading history and continue-reading |
| `history:write` | History write | Delete one history entry or clear history |
| `prefs:read` | Preferences read | Read account preferences |
| `prefs:write` | Preferences write | Patch account preferences |
| `ao3:read` | AO3 read | Cached AO3 data, AO3 reads, translations listing, AO3 audit |
| `ao3:write` | AO3 write | AO3 sessions/writes/authoring, translation jobs and local chapter/work translation |
| `admin:read` | Admin read | Admin diagnostics, accounts, libraries, metadata and integration config, API settings/key list |
| `admin:write` | Admin write | Mutate accounts, libraries, scans, metadata and integration config, API policy/key revocation |

### How methods map to scopes

For read/write scope families, safe methods (`GET`, `HEAD`, `OPTIONS`) require
the `:read` scope and every other method requires the `:write` scope. A few
subpaths have more specific classifications:

- `/works/{id}/cover`, `/pages/...`, `/page-manifest`, `/neighbors`, `/file`,
  `/resources/...`, `/chapters/...` use `media:read` for `GET`.
- `/series/{id}/cover` uses `media:read` for `GET`; other `/series` routes use
  `catalog:read`.
- `/works/{id}/like` uses `likes:read` for `GET` and `likes:write` for
  `PUT`/`POST`/`DELETE`.
- `/works/{id}/bookmarks...` uses the bookmark scopes; `/works/{id}/annotations`
  uses the annotation scopes.
- `/works/{id}/translate` and `/works/{id}/chapters/{idx}/translate` use
  `ao3:write` even though the work is local, because they drive the shared
  translation runtime.
- `/api/v1/client/me` accepts any active key; `/health` is public.

All route classification lives in
[`server/api/scopes.rs`](../server/crates/luthesca-server/src/server/api/scopes.rs).
New routes must be classified there; otherwise API keys receive `403`.

## Policy and limits

The instance singleton policy is stored in `library.db:api_settings`. Defaults
are chosen to make API access useful but bounded:

| Policy field | Default | Meaning |
| --- | --- | --- |
| `enabled` | `true` | Master switch for all Bearer API-key requests |
| `user_keys_enabled` | `true` | Allow non-admin accounts to create/rotate keys |
| `admin_keys_enabled` | `true` | Allow admin accounts to create/rotate keys |
| `max_keys_per_account` | `20` | Maximum active (unrevoked, unexpired) keys per account; range 1–1000 |
| `max_requests_per_minute` | `120` | Per-key rolling-minute request limit; range 1–100000 |
| `default_expiry_days` | `90` | Default key lifetime when creation omits `expires_in_days`; 0 means never; range 0–3650 |

Policy behavior:

- `enabled = false` makes all Bearer API requests return `503 api_disabled`,
  including already-issued keys. Existing browser sessions still work.
- `user_keys_enabled` / `admin_keys_enabled` gate creating and rotating new
  secrets for that role. Existing keys keep working unless the master switch is
  off.
- Key creation checks the number of active keys against
  `max_keys_per_account`. Revoked or expired keys do not count. Exceeding the
  cap returns `409 conflict`.
- A newly created key expires after `default_expiry_days` unless the request
  supplies `expires_in_days`. Passing `expires_in_days: 0` means no expiry;
  `1..=3650` selects that many days. Invalid values return
  `400 invalid_request`.
- Rate limits are sliding 60-second windows. The per-key limit is
  `max_requests_per_minute`. A separate per-IP flood guard applies
  `max_requests_per_minute × 4`, clamped to `300..=400000` requests per minute.
  Exceeding either returns `429 rate_limited` with a `Retry-After` header in
  whole seconds.
- Requests denied by a limit are not recorded by that limiter.
- `last_used_at` is refreshed at most once per minute per key to avoid a write
  on every API read.

## Errors and response conventions

Errors use one stable JSON shape:

```json
{
  "error": {
    "code": "insufficient_scope",
    "message": "api key lacks the required scope"
  }
}
```

Messages are fixed, non-secret descriptions. Request payloads, tokens, hashes,
and credentials are never echoed in error responses.

| HTTP | Error code | Typical cause |
| --- | --- | --- |
| 400 | `invalid_request` | Malformed body/query, invalid cursor, mixed cookie + Bearer credentials |
| 401 | `unauthorized` | Missing/invalid credentials, revoked/expired key, or inactive account |
| 403 | `forbidden` | Account lacks role/ACL access, route is unclassified, or route is browser-session-only |
| 403 | `insufficient_scope` | Key lacks the scope required by the route |
| 403 | `api_keys_disabled` | Role is not allowed to create/rotate keys by policy |
| 403 | `ao3_writes_disabled` | AO3 writes/authoring are disabled by configuration |
| 403 | `cross_origin_blocked` | Browser-session request failed Origin / `Sec-Fetch-Site` checks |
| 403 | `csrf_rejected` | Browser-session mutation lacked a valid CSRF token |
| 404 | `not_found` | Resource does not exist or is not visible to the account |
| 409 | `conflict` | Active-key cap reached, duplicate name/ID, rotating a revoked key |
| 429 | `rate_limited` | Per-key, per-IP, or login limit exceeded; see `Retry-After` |
| 502 | `upstream_error` | External service (AO3 or metadata provider) failed |
| 503 | `api_disabled` | Bearer API access is disabled by policy |
| 503 | `ao3_disabled` | AO3 integration is disabled by configuration |
| 500 | `internal_error` | Unexpected server/database failure |

Setup, registration, account, and admin library routes use additional
4xx codes (`setup_required`, `setup_locked` 410, `registration_disabled`,
`username_taken`, `invalid_library`, `invalid_library_path`,
`library_exists`, `configured_library`). Browser-session setup/auth routes are
not reachable with an API key.

`cross_origin_blocked` means the browser boundary rejected a mutating
request: a present `Sec-Fetch-Site` must be `same-origin`/`none`, and a
present `Origin` must match `server.base_url` (scheme + authority) or the
request `Host` authority. A `Host`-only match is accepted for self-hosted LAN
or reverse-proxy access when `base_url` names another host; with
`trust_proxy: true`, a present `X-Forwarded-Proto` must agree with the origin
scheme. Inactive accounts still answer `401 unauthorized` on login (never
`403`), so a disabled account cannot be told apart from a wrong password.

IDs are opaque strings. Timestamps are Unix milliseconds. Identifiers and
field values returned by the server should be passed back unchanged.

## Endpoint reference

All paths below are relative to `/api/v1`.

### Health and client discovery

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/health` (root, no `/api/v1`) | none | Public liveness probe, returns `ok` |
| `GET` | `/client/me` | any valid key or session | Account, permitted libraries, key metadata, rate limit, version |
| `GET` | `/api-docs` | any valid key or session | Rendered API reference (`docs/api.md`), TOC, raw markdown, live policy and scopes (backs `/api`) |
| `GET` | `/libraries` | `catalog:read` | Permitted, enabled library roots with work counts and scan timestamps |

### Catalog, search and series

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/works` | `catalog:read` | Keyset-paginated work list |
| `GET` | `/works/{id}` | `catalog:read` | Full metadata, chapters, cover palette, cover, progress, translation if present |
| `GET` | `/search` | `catalog:read` | Hybrid fuzzy + FTS5 search across visible works/series (and AO3 when enabled) |
| `GET` | `/series` | `catalog:read` | Keyset-paginated series index |
| `GET` | `/series/{id}` | `catalog:read` | Series metadata plus first page of its works and `continue_work` |

`GET /works` query parameters:

| Parameter | Values | Notes |
| --- | --- | --- |
| `library_id` | library ID | Must be readable; otherwise `403` |
| `media_type` | `manga`, `novel`, `book` | Optional filter |
| `tag` | tag name | Exact tag match, case-insensitive |
| `status` | `unread`, `reading`, `completed` | Based on the account's own progress |
| `sort` | `title` (default), `added`, `updated`, `series` | Determines cursor ordering |
| `cursor` | opaque `next_cursor` | Must match the same `sort` |
| `limit` | `1..=500` | Default `50` |

Summaries include IDs, series fields, title/author/summary/language, media
type/format/pipeline, page/chapter counts, cover URL, tags, timestamps, and the
calling account's own progress (if any).

`GET /search` accepts `q` (query text, including `@tag` includes and `!@tag`
excludes), optional `engine` (`hybrid` default, `nucleo`, or `fts`), `scope`
(comma-separated `works`, `series`, `ao3`, or `all`; default is works, series,
and AO3 when enabled), and `limit`. Hits are ACL-filtered; a search can never
reveal a title from a library the account cannot read.

`GET /series` accepts `cursor`, `limit` (default 50, max 500), optional
`library_id` (must be readable; otherwise `403`), optional `media_type`
(`manga`, `novel`, `book`), and optional `sort` (`title` default, or `updated`).
`GET /series/{id}` accepts `cursor` and `limit` (default 50, max 500).

### Media

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/works/{id}/cover` | `media:read` | `?size=thumb` (default) or `full` |
| `GET` | `/series/{id}/cover` | `media:read` | `?size=thumb` or `full` |
| `GET` | `/works/{id}/page-manifest` | `media:read` | Fixed-page dimensions, reading direction, double-page pairings |
| `GET` | `/works/{id}/neighbors` | `media:read` | Previous/next work in the same series |
| `GET` | `/works/{id}/file` | `media:read` | ACL-checked raw file with `Range` and ETag support (PDF.js etc.) |
| `GET` | `/works/{id}/resources/{*href}` | `media:read` | Allowlisted EPUB embedded resources, path-traversal protected |
| `GET` | `/works/{id}/pages/{idx}` | `media:read` | Rendered fixed-page image; optional `?max_edge=` hint |
| `GET` | `/works/{id}/pages/{idx}/text` | `media:read` | Selectable PDF/XPS text boxes JSON |
| `GET` | `/works/{id}/chapters/{idx}` | `media:read` | Sanitized reflowable chapter HTML plus block anchors |

Media responses use ETags and `If-None-Match` (`304`) where applicable. Covers,
page images, and resources are private/ACL-scoped, so shared caches must not
reuse them across accounts. Page and raw-file responses support single byte
ranges.

### Reading progress

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/progress` | `progress:read` | Recent progress across readable libraries; `limit` default 200, max 500 |
| `GET` | `/progress/{work_id}` | `progress:read` | One work's progress (`progress` is `null` when absent) |
| `PUT`, `POST` | `/progress/{work_id}` | `progress:write` | Upsert progress; `POST` is equivalent to `PUT` |
| `DELETE` | `/progress/{work_id}` | `progress:write` | Clear progress (mark unread); `204` |

Progress update fields:

```json
{
  "chapter_idx": 3,
  "page_idx": 0,
  "block_idx": 12,
  "char_offset": 480,
  "pct": 0.42,
  "completed": false,
  "updated_at": 1760000000000
}
```

- `chapter_idx` is 1-based; `page_idx`, `block_idx`, and `char_offset` are
  non-negative. `pct` is a finite fraction in `0.0..=1.0`.
- `pct` is chapter-relative for text works and page-fraction for fixed-page
  works. `total_pct` is computed by the server from chapter word weights (or
  pages) and is never accepted from the client.
- `completed` is sticky: once set or inferred at end-of-book, later writes
  cannot clear it. `finished_at` records the first completion time.
- `updated_at` is optional and used only as a stale-write guard. A payload more
  than 60 seconds behind the stored row is ignored and the canonical stored row
  is returned.
- An identical anchor/completion payload is a no-op and returns the stored row
  without advancing `updated_at` or history.

### Preferences

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/prefs` | `prefs:read` | Current account preferences object |
| `PATCH` | `/prefs` | `prefs:write` | Deep-merge a JSON object; `null` removes a key |

The patch body must be a JSON object and is size-capped at 64 KiB before and
after merging.

### Likes

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/likes` | `likes:read` | Liked works still readable by the account, newest like first; `limit` default 200, max 500 |
| `GET` | `/works/{work_id}/like` | `likes:read` | `{ "liked": bool, "liked_at": number | null }` |
| `PUT`, `POST` | `/works/{work_id}/like` | `likes:write` | Idempotently like the work |
| `DELETE` | `/works/{work_id}/like` | `likes:write` | Idempotently remove the like |

Likes are private per-account state. Every work lookup enforces the calling
account's library ACL; a like in a library whose grant was revoked no longer
appears in `GET /likes`.

### Bookmarks

There are two distinct bookmark resources:

**Position bookmarks** (`/bookmarks`) store a reading location and optional
label:

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/bookmarks` | `bookmarks:read` | Account bookmarks, newest first, ACL-filtered (up to 500) |
| `POST` | `/bookmarks` | `bookmarks:write` | Create one; returns `201 { "bookmark": … }` |
| `DELETE` | `/bookmarks/{id}` | `bookmarks:write` | Delete one; `{ "ok": true }` |
| `DELETE` | `/bookmarks?id=…` | `bookmarks:write` | Fetch-friendly delete variant |

`GET /bookmarks` returns `{ "bookmarks": [...] }`; `created_at` is Unix ms.
Omitted position fields default to `chapter_idx: 1` and zero for the rest, and
`label` is optional (up to 200 characters).

Create body:

```json
{
  "work_id": "w-a",
  "chapter_idx": 1,
  "page_idx": 0,
  "block_idx": 0,
  "char_offset": 0,
  "label": "Chapter 1"
}
```

**In-reader bookmarks** are scoped to a work and use
`/works/{id}/bookmarks`:

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/works/{id}/bookmarks` | `bookmarks:read` | Bookmarks for that work, newest first |
| `POST` | `/works/{id}/bookmarks` | `bookmarks:write` | Create; body fields `chapter_idx`, `page_idx`, `block_idx`, `char_offset`, `label`; returns `201` |
| `DELETE` | `/works/{id}/bookmarks/{bm_id}` | `bookmarks:write` | Delete; `204` |

Both bookmark listings wrap their array as `{ "bookmarks": [...] }`. Reader
bookmark creation returns `201 { "bookmark": … }`.

### Annotations

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/works/{id}/annotations` | `annotations:read` | List highlights/notes for the work |
| `POST` | `/works/{id}/annotations` | `annotations:write` | Create; returns `201 { "annotation": … }` |
| `PATCH` | `/annotations/{id}` | `annotations:write` | Update `note_md` and/or `color_slot`; `204` |
| `DELETE` | `/annotations/{id}` | `annotations:write` | Delete; `204` |

Create body:

```json
{
  "chapter_idx": 1,
  "start_block": 2,
  "start_offset": 0,
  "end_block": 2,
  "end_offset": 24,
  "selected_text": "selected passage",
  "note_md": "optional note",
  "color_slot": 0
}
```

`selected_text` is required (1–8192 bytes). `color_slot` is clamped to `0..=4`.
Every annotation is private to the account and its work is ACL-checked.

### Collections

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/collections` | `collections:read` | Account collections with ACL-visible item counts |
| `POST` | `/collections` | `collections:write` | Create; body `{ "name", "description"? }`; `201 { "collection": … }` |
| `GET` | `/collections/{id}` | `collections:read` | Collection plus ordered, ACL-filtered items |
| `PATCH` | `/collections/{id}` | `collections:write` | Rename/describe and/or replace ordered items |
| `DELETE` | `/collections/{id}` | `collections:write` | Delete; `{ "ok": true }` |

`PATCH /collections/{id}` accepts optional `name`, `description`, and `items`.
When `items` is present it is a full ordered list that replaces the collection
contents. Local work IDs and AO3 IDs prefixed with `ao3:` are supported. Local
work IDs are ACL-checked; duplicates are removed while preserving first-seen
order. Collection names are 1–100 characters, descriptions up to 2000
characters.

### Reading history

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/history` | `history:read` | Latest session per work, newest first; `limit` default 50, max 200; returns `{ "history": [...] }` |
| `GET` | `/history/continue` | `history:read` | Continue-reading shelf, deduplicated per series/work, ACL-scoped; optional `library_id` (must be readable; otherwise `403`); returns `{ "works": [...] }` |
| `DELETE` | `/history/{work_id}` | `history:write` | Remove one work from history; `{ "ok": true, "deleted": n }` |
| `DELETE` | `/history` | `history:write` | Clear all history; `{ "ok": true, "deleted": n }` |

### Events

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/events` | `catalog:read` | Server-Sent Events stream (scan, checkpoint, translation, shutdown, etc.) |

Keep the connection open and read `data:` frames. The same authentication rules
apply; Bearer requests do not require CSRF. Opening a stream counts as one
request for rate-limit purposes. Events are audience-filtered: scan and
metadata-match progress goes only to administrators, and AO3 translation
progress only to the owning account.

### AO3 integration and translation

These routes require the instance's AO3 integration to be enabled and the
owning account to have a configured AO3 session where upstream access is
needed. All `/ao3` routes use `ao3:read` for safe methods and `ao3:write` for
mutating methods.

**Reading and session** (`ao3:read` for GET, `ao3:write` for writes):

- `GET|DELETE /ao3/session`, `POST /ao3/session/{cookies,login,logout,ping,token}`,
  `POST /ao3/session/handoff`
- `GET /ao3/cached`, `/ao3/continue`, `/ao3/search`, `/ao3/tags`,
  `/ao3/known-tags`, `/ao3/tags/{tag}/works`, `/ao3/fandoms`,
  `/ao3/autocomplete`, `/ao3/lists/{kind}`, `/ao3/audit`
  - `/ao3/known-tags` queries locally persisted valid AO3 tags from the
    standalone, shareable `ao3_known_tags.db` (`q`, `kind`, `canonical`,
    `limit`, `offset`) with zero upstream AO3 fetches and returns
    `{ tags, total, counts }`.
  - `/ao3/autocomplete` and `/ao3/tags` serve locally stored Known Tags first
    (`source: "known"`) and only fetch from AO3 when no known tags match or
    when `live=1` / `refresh=1` is passed (`source: "ao3"`).
- `GET /ao3/works/{id}`, `/ao3/works/{id}/chapters/{idx}`,
  `/ao3/works/{id}/comments`, `/ao3/images/{hash}`
- `PUT|POST /ao3/works/{id}/progress` (`ao3:write`)
- `POST /ao3/images/fetch` (`ao3:write`)

**Reading writes** (`ao3:write`):

- `POST /ao3/works/{id}/comments`, `PATCH|DELETE /ao3/comments/{id}`
- `POST /ao3/works/{id}/kudos`
- `POST|DELETE /ao3/works/{id}/subscribe`
- `POST|DELETE /ao3/works/{id}/mark-for-later`
- `POST /ao3/works/{id}/mark-as-read`
- `POST /ao3/works/{id}/bookmark`, `PATCH|DELETE /ao3/bookmarks/{id}`

**Authoring** (`ao3:read` for forms/lists, `ao3:write` for saves/deletes):

- `GET /ao3/home`, `/ao3/skins`, `/ao3/skins/{id}/css`, `/ao3/compose/new`
- `POST /ao3/works`
- `GET /ao3/works/{id}/edit`, `/ao3/works/{id}/chapters/manage`,
  `/ao3/works/{id}/chapters/{idx}/edit`
- `PATCH|DELETE /ao3/works/{id}`
- `POST /ao3/works/{id}/publish`, `/ao3/works/{id}/chapters`
- `PATCH /ao3/works/{id}/chapters/{idx}`

**Translation** (`ao3:read` for GET, `ao3:write` for writes/cancellation):

- `GET|PATCH /ao3/translation/prefs`
- `GET|DELETE /ao3/translation/jobs`
- `POST|DELETE /ao3/works/{id}/translate`
- `POST|DELETE /ao3/works/{id}/chapters/{idx}/translate`
- `POST|DELETE /works/{id}/translate` (local work)
- `POST|DELETE /works/{id}/chapters/{idx}/translate` (local chapter)

The last two local translation routes still require `ao3:write`, matching the
API scope classifier.

### Administration

All `/admin` routes require the owning account to currently have the `admin`
role, in addition to the key carrying `admin:read` (safe methods) or
`admin:write` (mutating methods).

**API policy and key oversight:**

| Method | Path | Scope | Notes |
| --- | --- | --- | --- |
| `GET` | `/admin/api/settings` | `admin:read` | Policy, scope catalogue, and key stats |
| `PATCH` | `/admin/api/settings` | `admin:write` | Partial policy update |
| `GET` | `/admin/api/keys` | `admin:read` | Keys for all accounts; optional `?account_id=` filter; max 500 rows |
| `POST`, `DELETE` | `/admin/api/keys/{id}` | `admin:write` | Revoke any account's key |

`PATCH /admin/api/settings` accepts any subset of: `enabled`,
`user_keys_enabled`, `admin_keys_enabled`, `max_keys_per_account`,
`max_requests_per_minute`, `default_expiry_days`. Unknown fields and
out-of-range values return `400 invalid_request`.

Response shape:

```json
{
  "policy": {
    "enabled": true,
    "user_keys_enabled": true,
    "admin_keys_enabled": true,
    "max_keys_per_account": 20,
    "max_requests_per_minute": 120,
    "default_expiry_days": 90,
    "updated_at": 1760000000000
  },
  "scopes": [
    {
      "id": "catalog:read",
      "label": "Catalog read",
      "description": "Libraries, works, series, search and metadata.",
      "group": "Catalog",
      "admin_only": false
    }
  ],
  "stats": {
    "total": 3,
    "active": 2,
    "revoked": 1,
    "expired": 0,
    "accounts": 2
  }
}
```

Key lists include public prefixes, scopes, account owner/role, timestamps,
expiry, revocation, and computed `active` status. They never include plaintext
tokens or token hashes.

**Core administration:**

- `GET|POST /admin/accounts`, `PATCH /admin/accounts/{id}` — account listing,
  creation, role/active/password/grants updates
- `GET|POST /admin/libraries`, `PATCH|DELETE /admin/libraries/{id}` —
  database-managed library roots; `env.yaml` roots are read-only
- `POST /admin/scan` — trigger all-or-one-library incremental scan (`202`)
- `POST /admin/flush` — immediate WAL truncation
- `GET /admin/diagnostics` — version, uptime, WAL/database/pool/scan/fsync
  diagnostics

**Metadata matching and review:**

- `GET|PATCH /admin/external/metadata`
- `POST /admin/external/metadata/providers/{id}/ping`
- `PATCH /admin/libraries/{id}/metadata`
- `POST /admin/metadata/match`, `/admin/metadata/queue/clear`,
  `/admin/metadata/search`, `/admin/metadata/apply`
- `PATCH /admin/metadata/locks`
- `GET /admin/metadata/preview-image`
- `GET /admin/metadata/review`
- `GET /admin/metadata/review/{target_kind}/{target_id}`
- `POST /admin/metadata/review/{target_kind}/{target_id}/dismiss`

**AO3 configuration:**

- `GET|PATCH /admin/external/ao3`
- `GET /admin/external/ao3/known-tags/export` (download shareable `ao3_known_tags.db` SQLite snapshot)
- `POST /admin/external/ao3/known-tags/import` (merge an uploaded `ao3_known_tags.db` into the server)
- `POST /admin/external/ao3/flaresolverr/ping`
- `POST /admin/external/ao3/translation/ping`

### API-key management (browser sessions)

These endpoints are intentionally **browser-session only** (they call
`require_browser_session` and are classified `Deny` for Bearer keys). They are
cookie/CSRF protected and back the Settings → API access card:

| Method | Path | Notes |
| --- | --- | --- |
| `GET` | `/api-keys` | Account keys, `can_create`, current policy, scope catalogue |
| `POST` | `/api-keys` | Create key; returns `201 { "key", "token" }` with plaintext token once |
| `DELETE` | `/api-keys/{id}` | Revoke one of the account's keys (idempotent, `200`) |
| `POST` | `/api-keys/{id}/rotate` | Replace secret in place; returns `{ "key", "token" }` |

Create body:

```json
{
  "name": "Kobo sync",
  "scopes": ["catalog:read", "progress:read", "progress:write"],
  "expires_in_days": 90
}
```

`name` is trimmed and must be 1–80 characters with no control characters.
`expires_in_days` may be omitted (policy default), `0` (never), or `1..=3650`.
Rotation returns a new plaintext token once; the previous token stops working
immediately. It keeps the key ID, name, and stored scopes (revalidated against
the current account role), resets `created_at` and `last_used_at`, and renews an
already-expired key using the policy's default expiry. Rotating a revoked key
returns `409 conflict`.

## Pagination and filtering

Cursor-paginated endpoints (`GET /works`, `/series`, `/series/{id}`) return:

```json
{
  "items": [],
  "next_cursor": "opaque-or-null"
}
```

Pass `next_cursor` as `?cursor=` on the next request with the same `sort`.
Cursors are opaque base64url JSON, tied to the sort kind, and bounded in
length. A malformed cursor, a cursor for a different sort, or one with the
wrong shape returns `400 invalid_request`.

Non-cursor lists (`/likes`, `/progress`, `/history`, bookmarks) accept `limit`
and apply their per-route defaults and hard caps described above.

## Examples

### Catalog and media

```sh
# List works in a readable library, 20 at a time
curl -sS "$LUTHESCA_URL/api/v1/works?library_id=manga&limit=20" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN"

# Work detail
curl -sS "$LUTHESCA_URL/api/v1/works/$WORK_ID" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN"

# Download a cover to a file
curl -sS "$LUTHESCA_URL/api/v1/works/$WORK_ID/cover?size=thumb" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN" \
  -o cover.webp

# Search local and AO3 hits (AO3 only if enabled and in scope)
curl -sS "$LUTHESCA_URL/api/v1/search?q=lantern&scope=all" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN"
```

### Update progress

```sh
curl -sS -X PUT "$LUTHESCA_URL/api/v1/progress/$WORK_ID" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "chapter_idx": 2,
    "page_idx": 0,
    "block_idx": 4,
    "char_offset": 0,
    "pct": 0.5
  }'
```

### Like and unlike

```sh
curl -sS -X PUT "$LUTHESCA_URL/api/v1/works/$WORK_ID/like" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN"

curl -sS "$LUTHESCA_URL/api/v1/likes" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN"

curl -sS -X DELETE "$LUTHESCA_URL/api/v1/works/$WORK_ID/like" \
  -H "Authorization: Bearer $LUTHESCA_TOKEN"
```

### Manage policy as an administrator API key

An admin account can create a key with `admin:read`/`admin:write` (or use the
browser Admin → API tab). The owning account must remain an administrator for
these routes to work:

```sh
curl -sS -X PATCH "$LUTHESCA_URL/api/v1/admin/api/settings" \
  -H "Authorization: Bearer $ADMIN_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "max_requests_per_minute": 60,
    "default_expiry_days": 30
  }'
```

## Security notes

- Keys are shown only once. Store them in an OS keychain or a mode-0600 file,
  never in source control, URLs, or browser local storage.
- Keys are bound to one account. Revoking the key, revoking the account's
  library grants, demoting an administrator, or deactivating the account takes
  effect on the next API request without restarting the server.
- API-key requests are exempt from browser CSRF checks because they do not use
  browser cookies. If both a cookie and `Authorization` are sent, the request is
  rejected (`400`) rather than guessing which credential to honor.
- Browser-session routes preserve the existing Origin / `Sec-Fetch-Site` / CSRF
  flow. API-key management is session-only, so a compromised key cannot mint
  more keys or widen its own scopes.
- Responses and logs never include plaintext tokens or token hashes, with the
  single exception of the one-time plaintext token in the create and rotate
  responses. Admin key listings expose only prefixes.
- Rate limits are in-memory and reset on restart; expiry, revocation, account
  state, and policy are persisted in `library.db` and survive restarts.

## Source of truth

- Scope catalogue, validation, and route classification:
  [`crates/luthesca-server/src/server/api/scopes.rs`](../server/crates/luthesca-server/src/server/api/scopes.rs)
- Bearer authentication, policy, and rate limiting:
  [`crates/luthesca-server/src/server/api/runtime.rs`](../server/crates/luthesca-server/src/server/api/runtime.rs)
- Personal key management and `/client/me`:
  [`crates/luthesca-server/src/server/api/keys.rs`](../server/crates/luthesca-server/src/server/api/keys.rs)
- Admin policy and key oversight:
  [`crates/luthesca-server/src/server/api/admin.rs`](../server/crates/luthesca-server/src/server/api/admin.rs)
- Schema (`api_keys`, `api_settings`, `work_likes`):
  [`migrations_library/0009_api_keys.sql`](../server/migrations_library/0009_api_keys.sql)
- Integration coverage:
  [`crates/luthesca-server/tests/api_keys.rs`](../server/crates/luthesca-server/tests/api_keys.rs)
