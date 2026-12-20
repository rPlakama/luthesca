# Self-service registration — verification evidence

Real-server, real-browser and niri screenshot evidence for the optional
self-service account registration feature (`POST /api/v1/auth/register`,
config-gated by `security.allow_registration`, product default **off**).

- Feature commit: `5cc0d81 feat(auth): add optional self-service account registration`.
- Verified release binary: `/nix/store/nx5jcbj44q33rapakgvbr0wmf3b0b8kz-luthesca-server-0.1.0`
  (built with `nix build .#default` from a clean tree at that commit).
- Live demo server: `<http://127.0.0.1:8900>` (`scripts/ui-audit/demo.sh`),
  admin `admin` / test password, registration enabled **for the demo only** by
  the generated `.nix-state/ui-audit/env.yaml`
  (`security.allow_registration: true` written by
  `scripts/ui-audit/demo_lib.py`); the shipped default in `env.yaml.example`
  and the operator docs stays `false`.

## Screenshots

Captured on the live demo from a real Chromium window spawned through
`niri msg action spawn` on the dedicated niri workspace `luthesca-registration`,
resized to the logical viewport, driven over the DevTools Protocol, then
grabbed with `niri msg action screenshot-window` and cropped to the opaque
window content (niri drop shadow removed). Each PNG was validated with
`scripts/ui-audit/pngcheck.py`: exact IHDR/PNG decode, cropped size equals
`round(viewport × niri scale 1.25)` and a non-blank/uniformity check. The route,
document title, theme attribute and signed-in state for every shot were also
asserted in the live DOM before the capture.

| File | Route | Viewport (logical) | PNG | Theme | State shown |
| --- | --- | --- | --- | --- | --- |
| [desktop-dark-login.png](desktop-dark-login.png) | `/login` | 1440×900 | 1800×1125 | dark | Anon sign-in card with the "New to Luthesca? / Create account" action visible |
| [desktop-light-login.png](desktop-light-login.png) | `/login` | 1440×900 | 1800×1125 | light | Same sign-in card + "Create account" action in light M3 |
| [desktop-dark-register.png](desktop-dark-register.png) | `/login` (register card) | 1440×900 | 1800×1125 | dark | "Create account" card opened: username, display name, password, confirm + hints |
| [desktop-dark-register-error.png](desktop-dark-register-error.png) | `/login` (register card) | 1440×900 | 1800×1125 | dark | Real server 409 for a taken username: inline "That username is already taken.", `aria-invalid` on the username field, submit re-enabled |
| [mobile-dark-login.png](mobile-dark-login.png) | `/login` | 390×844 | 488×1055 | dark | Mobile sign-in card with the "Create account" action above the bottom navigation |
| [mobile-dark-register.png](mobile-dark-register.png) | `/login` (register card) | 390×844 | 488×1055 | dark | Mobile register form, top: title, subtitle and all four fields |
| [mobile-dark-register-actions.png](mobile-dark-register-actions.png) | `/login` (register card, scrolled) | 390×844 | 488×1055 | dark | Mobile register form, scrolled: primary "Create account" + secondary "Back to sign in" actions |

All form passwords in the screenshots are masked; only demo/test credentials
(demo admin username, test registration passwords) appear — no real secrets.

## Real-browser flow (CDP against the live demo)

Driven through the same real Chromium window used for the captures:

1. Anonymous `/login` shows the config-gated "Create account" action only
   because `GET /api/v1/setup` reports
   `{"needs_setup":false,"registration_enabled":true}`.
2. Clicking "Create account" swaps the M3 card to `data-auth-mode="register"`
   with the four expected fields (`register-username`,
   `register-display-name`, `register-password`, `register-password-confirm`)
   and document title "Create account".
3. Submitting a taken username (`admin`) returns a real `409 username_taken`:
   the inline error renders, the username field is marked invalid and the
   submit button is re-enabled (see the error screenshot).
4. Submitting a fresh username with a valid password and matching confirm
   performs the real `POST /api/v1/auth/register` and **auto-signs in**: the
   SPA lands on `/library`, `window.__luthesca.state.account.username` is the
   new user, and a same-origin `GET /api/v1/auth/me` returns
   `role: "user"` with `libraries: []` (no grants until an administrator
   grants library roots).
5. With `LUTHESCA_SECURITY_ALLOW_REGISTRATION=false` (env override on a
   temporary demo restart) the same anonymous `/login` renders **without**
   the "Create account" action (`document.querySelector('[data-auth-action="show-register"]')`
   is null, app state `registrationEnabled === false`), and
   `POST /api/v1/auth/register` returns
   `403 {"error":{"code":"registration_disabled",...}}`. The demo was then
   restarted with registration re-enabled.

## Real-server API transcript

`.nix-state/reg-verify/curl-transcript.txt` (script
`.nix-state/reg-verify/curl-transcript.sh`) — **26/26 assertions passed**
against the live demo, with `Origin: http://127.0.0.1:8900` and
`Sec-Fetch-Site: same-origin` as the SPA sends them:

- `GET /api/v1/setup` → `200 {"needs_setup":false,"registration_enabled":true}`.
- `POST /api/v1/auth/register` (fresh user) → `201`, account `role: "user"`,
  display name honoured, CSRF token returned, `Set-Cookie: luthesca_session=…;
  Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000`, password never echoed.
- `GET /api/v1/auth/me` with the register cookie → `200`, `role: "user"`,
  `libraries: []` (auto-login works, no grants).
- `GET /api/v1/libraries` with that session → `200 {"libraries":[]}`.
- Duplicate username → `409 {"error":{"code":"username_taken",...}}`, no
  `Set-Cookie` (no session minted).
- Weak password (`short`) → `400 {"error":{"code":"invalid_request",...}}`.
- Wrong `Origin` (`https://evil.example`) → `403
  {"error":{"code":"cross_origin_blocked",...}}`, no cookie.
- Cross-site `Sec-Fetch-Site: cross-site` → `403 cross_origin_blocked`.

## Scripted E2E note

`client/web/tests/shell-e2e.mjs` runs its registration assertions only in local
fixture mode (`runRegistrationPhase` / `probeRegistrationContract` are
fixture-gated), because an external server's registration config is
operator-owned; the external-mode run against the demo reports those checks as
skipped, and the canonical real-server browser E2E remains
`scripts/integration-smoke.sh` (which boots the release binary and runs the
shell harness against it). The registration-specific real-server evidence is
the curl transcript, the CDP browser flow and the screenshots above.

## Reproducing

```sh
# Demo with registration enabled (demo-only config change, product default off):
#   scripts/ui-audit/demo_lib.py writes `security.allow_registration: true`
LUTHESCA_UI_AUDIT_REBUILD=1 scripts/ui-audit/demo.sh restart
curl -s http://127.0.0.1:8900/api/v1/setup   # registration_enabled: true

# Real-server API transcript (creates throwaway regverify-* accounts):
bash .nix-state/reg-verify/curl-transcript.sh

# Screenshots + real-browser registration check (niri session required):
bash .nix-state/reg-verify/capture-registration.sh all

# Disabled-config check: restart the demo with
#   LUTHESCA_SECURITY_ALLOW_REGISTRATION=false scripts/ui-audit/demo.sh start
# then (after restoring the demo) verify /api/v1/setup reports false.
```

The capture driver and its machine-readable reports live under the gitignored
`.nix-state/reg-verify/` tree (`capture/`, `final-pngcheck/`).
