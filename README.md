# Card importer

A small, private web app for moving Fujifilm camera files into a photo library.
Imports are **read-only**, verified with SHA-256, and never overwrite existing
files.

> **Current limitation**
>
> The app cannot mount a card yet. It requires an already mounted card and a
> manual start. Reader detection is informational only. Container-managed
> mounting has not been implemented or tested on the NAS. Automatic imports
> and deletion are not available.

## What an import looks like

Choose a date (today by default) and a name, or enter a complete folder name
in expert mode. For example, `2026-12-17` and `Tolles Event` produce:

```text
Pictures/
└── 2026-12-17_Tolles_Event/
    ├── heic/100FUJI/DSCF0001.heic
    ├── raw/100FUJI/DSCF0001.RAF
    └── other/100FUJI/DSCF0002.JPG
```

The app scans all regular files under `DCIM` and preserves their camera
subfolders. The UI previews up to five files from the configured source. Reader
detection and the configured source are independent: the preview does not
prove that the detected card is mounted at the source path.
HIF files are **renamed**, not converted; their bytes are unchanged,
so changing the extension does not guarantee compatibility. Other files,
including video, go into `other/`. Spaces in the date-and-name mode become
underscores. An existing import folder is never reused.
An interrupted or failed import may leave verified files in its new folder;
the job history reports the error and a new folder name is required to retry.

Each file is copied to a temporary file, flushed, read back and checked against
the source before publication. Keep the card and destination attached and
unchanged during an import. Verification is not a substitute for a separate
backup.

## Run with Docker Compose

The private image is published at
`ghcr.io/daullmer/fuji-sd-nas-importer:latest` for `linux/amd64`. Authenticate
Docker to GHCR with an account allowed to pull the package, then configure
the app:

```bash
umask 077
cp .env.example .env
chmod 600 .env
nano .env
unset IMPORTER_PASSWORD IMPORTER_CARD_PATH IMPORTER_PICTURES_PATH \
  IMPORTER_DATA_PATH IMPORTER_READER_SYSFS IMPORTER_INSECURE_COOKIES \
  IMPORTER_UID IMPORTER_GID
docker compose --env-file .env -f docker-compose.yml config -q
docker compose --env-file .env -f docker-compose.yml pull
docker compose --env-file .env -f docker-compose.yml up -d
```

Fill in the required values in `.env`; do not overwrite an existing `.env`
when copying the template. Run these commands in the directory containing
both `.env` and the repository's `docker-compose.yml`. The explicit
`--env-file` supplies values for Compose interpolation, including the host
volume paths. Single-quote the
password to prevent `$` from being interpreted; escape a single quote in the
password as `\'`. The file contains a password, so keep it private and do not
commit or share it. The GHCR token is separate and does not go in this file.
Already exported shell variables take precedence over values in `.env`, so
the commands above unset any left over from an earlier setup. Avoid sharing
the output of `docker compose config` without `-q`: it contains the password.

| Variable | Purpose |
| --- | --- |
| `IMPORTER_PASSWORD` | Unique login password, at least 16 characters |
| `IMPORTER_CARD_PATH` | Host path of an **already mounted** card |
| `IMPORTER_PICTURES_PATH` | Host pictures directory |
| `IMPORTER_DATA_PATH` | Persistent directory for SQLite job history |
| `IMPORTER_UID`, `IMPORTER_GID` | Numeric NAS identity for the container, default `10001:10001` |
| `IMPORTER_READER_SYSFS` | Optional Linux sysfs path of the reader's USB port, for detection only |
| `IMPORTER_INSECURE_COOKIES` | Set to `1` only for local HTTP testing; otherwise keep `0` |

`docker-compose.yml` binds host port 18764 to loopback and drops container
capabilities. The configured UID/GID needs read access to the card and write
access to the pictures and database directories. Set `IMPORTER_UID` and
`IMPORTER_GID` to the numeric identity that should create files, for example
using `id -u USERNAME` and `id -g USERNAME` on the NAS. Changing this identity
also requires access to the existing SQLite database and its directory.
Check the NAS ACLs and user mapping rather than running the container as root.

New directories and files use normal creation modes, allowing the filesystem's
inheritable ACLs and umask to apply. Ownership comes from the container's
configured identity and the filesystem, not from copying the parent owner.
NFSv4 ACL inheritance and SMB access depend on the dataset configuration and
must be checked on the NAS. Inherited access may also apply to hidden temporary
files while an import is in progress; use a trusted destination. Existing
imports are not changed.
The source and destination must be separate, trusted directories. A bind mount
does not automatically pick up a card mounted later: mount it before starting
the app and restart the app when changing cards.

The login uses a 12-hour HTTP-only, same-site session cookie. **Use an HTTPS
reverse proxy**; configure it to preserve the `Host` header and disable SSE
buffering. Never expose the app directly to the internet or send credentials
over an unencrypted network. For local loopback-only testing over HTTP, set
`IMPORTER_INSECURE_COOKIES=1`; do not use that setting for network access.
Sessions are cleared when the service restarts.

For diagnostics, run `docker compose --env-file .env -f docker-compose.yml logs -f`.
Logs include import paths and filenames, progress, and errors; they do not
include passwords or session tokens. Treat the logs as private.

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

**Detection does not mount a card or select the import source.** The app still
requires the separate, already mounted card path described above. Detection is
untested on the NAS and must not be used as proof of card identity. Enabling
automatic mounting will require a separately reviewed device-access design:
granting access to all block devices with major 8 would also expose the NAS's
SATA disks. A fixed device-number rule alone is not tied to the reader port and
could grant access to a different device if its number is reused. Mounting in
the container also requires addressing mount privileges and the security
profiles; neither device access nor mount privileges have been enabled.

CI tests the Rust code, builds the image and smoke-tests its login before
publishing from `main`. Pull requests build and test without publishing.
