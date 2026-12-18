# AGENTS.md

Technical notes for coding agents and maintainers. User-facing docs live in `README.md`.

## Rules

- Never delete, format or modify the card. Deletion is not implemented; any future version must be opt-in, confirmed, and fail safe.
- Never overwrite existing files; copy to temp, flush, read back, compare SHA-256, then publish.
- No raw SQL (use SeaQuery). Keep authentication and the configured UID/GID behaviour. Ordinary Docker Compose, not a TrueNAS app.
- Commit trailer: `Co-authored-by: Copilot App <223556219+Copilot@users.noreply.github.com>`. Verify the repo is private before pushing (`gh repo view --json visibility`).
- Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --locked`. CI publishes the GHCR image only from `main`.

## Layout

`src/main.rs` entry point; `server.rs` startup/router; `state.rs` app state; `auth.rs` login, sessions, origin check; `api.rs` endpoints; `assets.rs` embedded web files from `web/`; `imports.rs` scan/preview/copy; `db.rs` SQLite; `reader.rs` sysfs reader detection; `automount.rs` shared card state; `mounter.rs` mount helper state machine; `src/tests/` binary-level tests; `lib.rs` `copy_verified`.

## Behaviour

- Every file under `DCIM` is flattened into `heic/` (`.hif` renamed to `.heic`, bytes unchanged), `raw/` or `other/`. Duplicate names (case-insensitive) fail before anything is copied. Optional `heif_only` imports only HIF files.
- Existing import folders are never reused. Failed imports may leave verified files.
- Login: 12-hour HTTP-only same-site cookie, rate limiting, same-origin check on non-GET requests. Logs contain paths and filenames, never secrets.
- New files use normal creation modes so dataset ACL inheritance applies; ownership comes from the container UID/GID.

## Automatic mounting

`docker-compose.automount.yml` starts as root (`cap_drop ALL` plus `SYS_ADMIN, SETUID, SETGID, SETPCAP`, `no-new-privileges`, `apparmor=unconfined`, read-only host `/dev` at `/host-dev`, `device_cgroup_rules: b 8:* r`). `docker/automount-entrypoint.sh` uses `setpriv` to run `importer mount-helper` (only `CAP_SYS_ADMIN`) as the importer UID, then execs the web service with no capabilities.

- The helper finds the single partition at `IMPORTER_READER_SYSFS`, verifies `/host-dev/<name>` matches sysfs `dev`, mounts read-only (`exfat` then `vfat`, `ro,nosuid,nodev,noexec`) at `/card`, and re-checks `diskseq`.
- States: Idle, Mounted, Releasing, Released, Failed. Released/Failed are sticky until the `diskseq` changes. Removal or swap triggers `MNT_DETACH`.
- State is `/run/importer/state.json` (written every 2s; older than 10s is an error). The web service requests unmount by writing the `diskseq` to `/run/importer/release`, only after a successful, recorded import.
- Imports and previews require state Mounted.
- The host udev rule (`host/99-lenscache.rules`) gives only the reader's partitions to the importer GID. The container can see all major-8 devices; only file permissions protect SATA disks. Weak boundary, not hardened.

## Hardware notes

UGREEN DXP4800 Plus, TrueNAS SCALE 25.10.8, Genesys Logic reader `05e3:0749` at `/sys/devices/pci0000:00/0000:00:0d.0/usb2/2-3`, exFAT cards, Docker cgroup v2 with AppArmor and builtin seccomp. Device names like `sde1` are not stable; identity comes from the USB port and `diskseq`. One mount/import/release cycle is validated; repeated hot-plug is not.

## Local test without Docker

From the repository root, create a disposable test card and start the app:

```bash
TEST_DIR=$(mktemp -d)
mkdir -p "$TEST_DIR/card/DCIM" "$TEST_DIR/photos" "$TEST_DIR/data"
printf 'sample' > "$TEST_DIR/card/DCIM/test.HIF"
echo "Test files: $TEST_DIR"
IMPORTER_PASSWORD=only-a-test-password \
IMPORTER_INSECURE_COOKIES=1 \
IMPORTER_LISTEN=127.0.0.1:18764 \
IMPORTER_SOURCE="$TEST_DIR/card" \
IMPORTER_DESTINATION="$TEST_DIR/photos" \
IMPORTER_DATABASE="$TEST_DIR/data/importer.sqlite" \
cargo run --locked
```

Open [localhost:18764](http://127.0.0.1:18764), sign in with
`only-a-test-password`, and start an import. Stop the service with Ctrl+C.
This tests neither card mounting nor real hardware.

## Reader notes

On the reported DXP4800 Plus running TrueNAS SCALE 25.10.8, the inserted card
appeared as an unmounted exFAT partition on a Genesys Logic USB reader
(`05e3:0749`), and the exFAT kernel module was present. A path such as
`/dev/sde1` is not a stable reader identity. The access, mount permissions,
hot-plug behavior and card-removal handling for container-managed mounting
remain unverified on that system. The current Compose example deliberately
grants no device access or mount privileges.

In one host-side insertion/removal observation, `/dev/sde` (8:64) and its
exFAT partition `/dev/sde1` (8:65) appeared together and both disappeared on
removal. Block-device uevents identified the same USB port. This does not
establish that those numbers will remain available or refer to the reader
after a reboot, another device insertion, or a later card swap. The observed
Docker configuration uses cgroup v2, AppArmor, and the built-in seccomp profile.

For this reader, the reported USB device path is
`/sys/devices/pci0000:00/0000:00:0d.0/usb2/2-3`. Setting
`IMPORTER_READER_SYSFS` to that path enables an informational reader status in
the UI. Discovery checks the `05e3:0749` vendor and product IDs and looks for
partitions under that specific port; it does not depend on a serial number,
card UUID, or names such as `sde1`. Port paths can change after hardware or
firmware changes. Ambiguous partitions and mismatched devices are reported
instead of being selected.

Without this mode, detection does not mount a card or select the import source,
and must not be used as proof of card identity.

CI tests the Rust code, builds the image and smoke-tests its login before
publishing from `main`. Pull requests build and test without publishing.
