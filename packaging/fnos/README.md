# Skykeep on fnOS

Early headless port. It is **not a fully working Skykeep yet**: the process
model, packaging, login, the per-user library and read-only Notes sync are in
place; the other apps, writes and most desktop integrations are not.

## Build environment

fnOS 1.2.1202 is Debian 12 with glibc 2.36. The desktop Linux packages are
built on glibc 2.39, so fnOS binaries must come from a Debian 12 image.

- `Dockerfile`: Debian 12.11 base, Rust 1.98.1, Node 24.20.0, fnpack 1.3.4
- `Dockerfile.cn`: same, with Debian apt, Rust and crates.io via USTC and
  Node/npm via npmmirror
- `dev-container.sh`: starts a persistent container with one cache volume
  (`skykeep-fnos-dev-cache`) holding Cargo, npm, the build target and HOME

```sh
docker build -f packaging/fnos/Dockerfile.cn \
  -t skykeep-fnos-build:debian12-cn packaging/fnos
packaging/fnos/dev-container.sh
docker exec -it -w /work skykeep-fnos-dev bash
```

The container target is deliberately separate from the host's `target/`:
host artifacts linked against glibc 2.39 must not reach a fnOS binary.

## Current code

- `crates/quince-fnos`: `skykeep-fnos`, with two modes:
  - supervisor on `${TRIM_APPDEST}/app.sock` (or `SKYKEEP_GATEWAY_SOCKET`)
  - one worker per NAS UID, with `${TRIM_PKGVAR}/users/<uid>/` as its state
- The supervisor reads `X-Trim-Userid` / `X-Trim-Isadmin`, refuses non-admins,
  starts a worker lazily and forwards HTTP to it. It keeps no Apple state.
- A worker opens the Apple session through `quince-auth`'s file store
  (`session.json` in plaintext under its private user directory) and opens
  that user's `quince-core` library in the same directory. Signing in claims
  the library for the account (switching accounts clears the old account's
  rows).
- Worker commands implemented so far: `auth_status`, `auth_resume`,
  `auth_sign_in`, `auth_submit_code`, `auth_two_factor_options`,
  `auth_request_code`, `auth_resend_code`, `auth_send_sms`,
  `auth_submit_sms_code`, `auth_sign_out`; `account_services`,
  `account_info`, `account_unsent`, `data_access_status`, `outbox_status`,
  `sync_all`, `sync_some`, `sync_status`; and read-only Notes commands
  (`note_folders`, `notes_in`, `notes_search`, `note_counts`, `note_row`,
  `note_body`, `note_runs`, `note_pictures`). Notes sync is wired; the other
  five services are reported as unavailable until their passes are added.
- `packaging/fnos/frontend/` is a separate npm project that builds the
  existing React UI for `/app/skykeep/`. It imports the untouched original
  `src/main.tsx` by relative path and maps fnOS's entry paths
  (`/app/skykeep/notes`, `/drive`, …) to the `?app=` query the interface
  already uses. It supplies browser shims for `@tauri-apps/api/core` and
  `/event`. The event shim first gets a 30-second, one-time ticket from the
  authenticated HTTP endpoint and then opens a WebSocket to
  `/app/skykeep/api/events`; each worker publishes `quince://synced` (and
  later other events) to its own event bus, and the supervisor binds the
  ticket to that user's worker. The ticket is needed because fnOS's gateway
  does not reliably pass the `X-Trim-*` headers on a WebSocket upgrade. This
  works across browser windows/profiles and for background work, not just a
  sync started in one page.
  The desktop project's `src/`, `vite.config.ts` and `package.json` are not
  changed.
- `packaging/fnos/skykeep/`: fnOS package (`skykeep`, `platform=x86`) with a
  settings entry and six app entries sharing `app.sock`, plus a `skykeep`
  `data-share`.

Not yet wired: Reminders/Calendar/Contacts/Drive/Photos sync and read
commands, all write commands, events beyond a finished sync, media URLs, FUSE,
and a release build.

## Package and run

Inside the dev container:

```sh
packaging/fnos/skykeep/build.sh
```

That builds the debug binary and the fnOS frontend (installing the frontend's
own dependencies if needed), copies them into the package and runs
`fnpack build --nosign`. The result is
`packaging/fnos/skykeep/skykeep.fpk`; it is unsigned and for local
installation only. Set `SKYKEEP_FNOS_PROFILE=release` for a release binary.

The frontend project can also be built on its own:

```sh
npm --prefix packaging/fnos/frontend ci
npm --prefix packaging/fnos/frontend run build
```

The test package needs a local install through fnOS's app center (or
`appcenter-cli` as root) to exercise its gateway entries.

## GitHub Actions

[`.github/workflows/fnos.yml`](../../.github/workflows/fnos.yml) builds this
package independently of the desktop CI. It triggers on pushes to the `fnos`
branch (for changes that can affect the fnOS build) and on manual dispatch; the
other workflows listen to `main`, pull requests, tags or their own branches, so
a push to `fnos` runs this workflow alone. It can also be dispatched by hand
from the `fnos` branch (or with `gh workflow run fnos.yml --ref fnos`).

The workflow builds the Debian 12 image from `packaging/fnos/Dockerfile`, runs
`cargo fmt`, Clippy and the fnOS tests in it, then runs
`packaging/fnos/skykeep/build.sh` and uploads the unsigned `.fpk` and its
SHA-256 file. Choose `release` in the dispatch to build a release binary instead
of the default debug binary.
