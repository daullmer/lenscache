<p align="center">
  <img src="web/logo.svg" alt="Lenscache logo" width="112" height="112">
</p>

<h1 align="center">Lenscache</h1>

<p align="center">
  <strong>Slide in the SD card. Get your photos on the NAS, verified.</strong><br>
  A small, private web app that moves Fujifilm camera files from a card reader
  into your photo library, checks every byte, and gets out of the way.
</p>

---

## Why Lenscache

- **Hands-off card handling.** Insert the card and it is mounted read-only
  automatically. After a successful import it is unmounted, so you can pull it out
  safely.
- **Verified copies.** Every file is copied to a temporary file, flushed, read back
  and compared by SHA-256 with the source before it appears in your library.
- **Never destructive.** Existing files are never overwritten, and the card is
  never modified, formatted or deleted from. Deletion does not exist yet.
- **Organised the way you shoot.** Photos land in `heic/`, `raw/` and `other/`
  inside a dated folder, without the camera's `100_FUJI` clutter.
- **Know what you are importing.** The UI shows how many files are on the card,
  split into HIF, RAW and other, plus a preview. One checkbox imports only the HIF
  photos.
- **Phone friendly and private.** Password login, live progress, history, and a
  single lightweight container with no cloud and no telemetry.

> **Status**
>
> Imports always start manually; automatic imports and deletion are not
> available. Automatic read-only mounting and unmounting
> (`docker-compose.automount.yml`) completed one real import on the reported
> DXP4800 Plus / TrueNAS SCALE 25.10.8 system; repeated hot-plug is still being
> validated. It needs more privilege than the default setup, so read [Automatic mounting](#option-a-automatic-mounting-experimental-recommended) first. The default
> `docker-compose.yml` expects an already mounted card.

## What an import looks like

Choose a date (today by default) and a name, or enter a complete folder name
in expert mode. For example, `2026-12-17` and `Tolles Event` produce:

```text
Pictures/
└── 2026-12-17_Tolles_Event/
    ├── heic/DSCF0001.heic
    ├── raw/DSCF0001.RAF
    └── other/DSCF0002.JPG
```

Lenscache scans all regular files under `DCIM` and puts them directly into
`heic/`, `raw/` or `other/`; camera folders such as `100_FUJI` are dropped. If
two files would get the same name (for example `DSCF0001.RAF` in two camera
folders), the import fails before copying anything. The UI shows the number of
files on the source split into HIF, RAW and other, plus a preview of up to five.
Tick **Only import HIF photos** to skip everything else. Without automatic
mounting, reader detection and the configured source are independent: the
preview does not prove that the detected card is mounted at the source path.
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

## Getting started

The private image is published at `ghcr.io/daullmer/lenscache:latest` for
`linux/amd64`. Authenticate Docker to GHCR with an account allowed to pull the
package, then create the configuration:

```bash
umask 077
cp .env.example .env
chmod 600 .env
nano .env
```

Fill in the required values in `.env`; do not overwrite an existing `.env`
when copying the template. Run the commands below in the directory containing
`.env` and the Compose file. The explicit
`--env-file` supplies values for Compose interpolation, including the host
volume paths. Single-quote the
password to prevent `$` from being interpreted; escape a single quote in the
password as `\'`. The file contains a password, so keep it private and do not
commit or share it. The GHCR token is separate and does not go in this file.
Already exported shell variables take precedence over values in `.env`, so
the commands below unset any left over from an earlier setup. Avoid sharing
the output of `docker compose config` without `-q`: it contains the password.

| Variable | Purpose |
| --- | --- |
| `IMPORTER_PASSWORD` | Unique login password, at least 16 characters |
| `IMPORTER_CARD_PATH` | Option B only: host path of an **already mounted** card |
| `IMPORTER_PICTURES_PATH` | Host pictures directory |
| `IMPORTER_DATA_PATH` | Persistent directory for SQLite job history |
| `IMPORTER_UID`, `IMPORTER_GID` | Numeric NAS identity for the container, default `10001:10001` |
| `IMPORTER_READER_SYSFS` | Linux sysfs path of the reader's USB port; required for Option A, detection only for Option B |
| `IMPORTER_INSECURE_COOKIES` | Set to `1` only for local HTTP testing; otherwise keep `0` |

Choose how the card reaches the container:

### Option A: Automatic mounting (experimental, recommended)

`docker-compose.automount.yml` mounts the card for you and unmounts it after a
successful import. It runs one container with two processes started
by `docker/automount-entrypoint.sh`:

- a **mount helper** (`importer mount-helper`) running as the importer UID/GID
  with only `CAP_SYS_ADMIN`. Every two seconds it finds the single partition on
  `IMPORTER_READER_SYSFS`, checks that `/host-dev/<name>` is exactly that
  block device, and mounts it at `/card` read-only (`nosuid,nodev,noexec`, exFAT
  or FAT). It re-checks the kernel disk sequence number (`diskseq`) after
  mounting, so a swapped card or a reused `sde1` name is detected and unmounted.
- the **web service** with no capabilities. It cannot mount anything; it only
  asks the helper to unmount, and only after an import completed and was
  recorded. The request names the card's `diskseq`, which the helper must still
  match.

Behaviour: an ambiguous card (several partitions) or a failed mount is never
retried until the card is removed; removal lazily unmounts the stale mount; and
after a successful import the card is unmounted and not mounted again until it
is removed and reinserted. A failed import leaves the card mounted so you can
retry. Imports and the preview are refused unless the helper reports a mounted
card. Status is shared through `/run/importer/state.json`; a state older than ten
seconds is treated as an error.

Requirements and risks:

1. Keep the host udev rule so only the reader port's partitions are accessible
   to the importer GID:
   `SUBSYSTEM=="block", ENV{DEVTYPE}=="partition", KERNELS=="2-3", ATTRS{idVendor}=="05e3", ATTRS{idProduct}=="0749", GROUP="10001", MODE="0640", SYMLINK+="fuji-sd-card"`.
   `GROUP` must match `IMPORTER_GID`.
2. The container sees the host `/dev` read-only and has a device-cgroup rule for
   all major-8 devices, which includes the NAS SATA disks. Only host file
   permissions keep the importer from opening them. A process with
   `CAP_SYS_ADMIN` is a weak boundary; this is not a hardened design.
3. AppArmor is disabled for the container (`apparmor=unconfined`), as the earlier
   NAS test required. A tailored profile would be better.
4. The container starts as root only to drop privileges.

Start it with
`docker compose --env-file .env -f docker-compose.automount.yml pull` and then
`... up -d`. Set `IMPORTER_READER_SYSFS`; `IMPORTER_CARD_PATH` is not used. Check
`docker logs` for `Mount helper:` lines. Remove the card, insert it again and
watch the UI to validate hot-plug. Nothing here deletes or formats a card, and
verification is not a substitute for a separate backup.

```bash
unset IMPORTER_PASSWORD IMPORTER_CARD_PATH IMPORTER_PICTURES_PATH \
  IMPORTER_DATA_PATH IMPORTER_READER_SYSFS IMPORTER_INSECURE_COOKIES \
  IMPORTER_UID IMPORTER_GID
docker compose --env-file .env -f docker-compose.automount.yml config -q
docker compose --env-file .env -f docker-compose.automount.yml pull
docker compose --env-file .env -f docker-compose.automount.yml up -d
```

### Option B: Without automatic mounting

`docker-compose.yml` binds host port 18764 to loopback, drops all container
capabilities and needs no device access. Mount the card on the host yourself and
set `IMPORTER_CARD_PATH` to it. A bind mount does not pick up a card mounted
later: mount it before starting the app and restart the app when changing cards.
Reader detection (`IMPORTER_READER_SYSFS`) is informational only; it does not
select the import source and must not be used as proof of card identity.

```bash
unset IMPORTER_PASSWORD IMPORTER_CARD_PATH IMPORTER_PICTURES_PATH \
  IMPORTER_DATA_PATH IMPORTER_READER_SYSFS IMPORTER_INSECURE_COOKIES \
  IMPORTER_UID IMPORTER_GID
docker compose --env-file .env -f docker-compose.yml config -q
docker compose --env-file .env -f docker-compose.yml pull
docker compose --env-file .env -f docker-compose.yml up -d
```

### Permissions, HTTPS and logs (both options)

The configured UID/GID needs read access to the card and write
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
The source and destination must be separate, trusted directories.

The login uses a 12-hour HTTP-only, same-site session cookie. **Use an HTTPS
reverse proxy**; configure it to preserve the `Host` header and disable SSE
buffering. Never expose the app directly to the internet or send credentials
over an unencrypted network. For local loopback-only testing over HTTP, set
`IMPORTER_INSECURE_COOKIES=1`; do not use that setting for network access.
Sessions are cleared when the service restarts.

For diagnostics, run `docker compose --env-file .env -f <compose file> logs -f`.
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

Without this mode, detection does not mount a card or select the import source,
and must not be used as proof of card identity.

CI tests the Rust code, builds the image and smoke-tests its login before
publishing from `main`. Pull requests build and test without publishing.
