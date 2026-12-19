<p align="center">
  <img src="web/logo.svg" alt="Lenscache logo" width="112" height="112">
</p>

<h1 align="center">Lenscache</h1>

<p align="center">
  <strong>Slide in the SD card. Get your photos on the NAS, verified.</strong><br>
  A small, private web app that imports Fujifilm camera files from a card reader
  into your photo library and checks every byte.
</p>

---

## Features

- **Automatic card handling.** The card is mounted read-only when inserted and
  unmounted after a successful import.
- **Verified copies.** Each file is read back and compared by SHA-256 before it
  appears in your library. Existing files are never overwritten.
- **Tidy folders.** Files land in `heif/`, `raw/` and `other/` inside a dated
  folder, without camera folders like `100_FUJI`.
- **See before you import.** File counts by type (HIF, RAW, other), a short
  preview, and an option to import only HIF photos.
- **Phone friendly.** Password login, live progress and history in one small
  container.

```text
Pictures/
└── 2026-12-17_Tolles_Event/
    ├── heif/DSCF0001.heif
    ├── raw/DSCF0001.RAF
    └── other/DSCF0002.JPG
```

> **Status:** the card is never modified: no deleting, no formatting. Automatic
> mounting is experimental and has completed one real import on a UGREEN DXP4800
> Plus running TrueNAS SCALE 25.10.8. Verification is not a backup; keep a
> separate one.

## Setup

You need Docker Compose on the NAS, a pictures folder, and a folder for the app's
database.

### 1. Folder permissions

Lenscache runs as a normal user (default UID/GID `10001`), never as root for the
import. It needs **write** access to the pictures folder and the data folder.

1. Create a user (or reuse one) and note its IDs: `id -u USERNAME`, `id -g USERNAME`.
2. Give that user write access to the pictures dataset (on TrueNAS: dataset
   permissions / ACL, with inheritance so new files match the folder).
3. Make the data folder writable by the same user, for example
   `chown 10001:10001 /mnt/POOL/lenscache-data`.
4. Put the IDs in `.env` as `IMPORTER_UID` and `IMPORTER_GID`.

New files take the ownership and ACLs your dataset gives that user. Check the
result over SMB after the first import.

### 2. Configure

```bash
cp .env.example .env
chmod 600 .env
nano .env
```

| Variable | Meaning |
| --- | --- |
| `IMPORTER_PASSWORD` | Login password, at least 16 characters |
| `IMPORTER_PICTURES_PATH` | Host folder for imports |
| `IMPORTER_DATA_PATH` | Host folder for the job history |
| `IMPORTER_UID`, `IMPORTER_GID` | User and group that create files |
| `IMPORTER_READER_SYSFS` | USB port of the card reader (automatic mounting) |
| `IMPORTER_CARD_PATH` | Already mounted card (manual mode only) |
| `RUST_LOG` | Log verbosity (`error`, `warn`, `info`, or `debug`; defaults to `info`) |

Application logs include timestamps and severity levels. Set `RUST_LOG=debug`
to include per-file copy details.

The image is `ghcr.io/daullmer/lenscache:latest`. Log in to GHCR first
(`docker login ghcr.io`) while the repository is private.

### 3a. Automatic mounting (experimental, recommended)

**Host permission for the reader.** The container may only read the reader's
partition. Find the port and IDs while the card is inserted:

```bash
lsblk -o NAME,TRAN,FSTYPE
udevadm info -a -n /dev/sdX1 | grep -E 'KERNELS|idVendor|idProduct'
```

Edit [`host/99-lenscache.rules`](host/99-lenscache.rules) to match (the port
`KERNELS`, vendor/product IDs, and `GROUP` = your `IMPORTER_GID`), then install it:

```bash
sudo cp host/99-lenscache.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger --subsystem-match=block
```

Set `IMPORTER_READER_SYSFS` to the reader's sysfs path (for the DXP4800 Plus:
`/sys/devices/pci0000:00/0000:00:0d.0/usb2/2-3`), then start:

```bash
docker compose --env-file .env -f docker-compose.automount.yml pull
docker compose --env-file .env -f docker-compose.automount.yml up -d
```

Good to know:

- This mode needs more container privilege (`CAP_SYS_ADMIN` for a small mount
  helper, host `/dev` read-only, AppArmor off). The web part has none.
- After a successful import the card is unmounted. Remove and reinsert it to
  import again. A failed import leaves it mounted so you can retry.
- TrueNAS may reset `/etc` on updates, so check the rule still exists after one.

### 3b. Without automatic mounting

Mount the card on the host yourself, set `IMPORTER_CARD_PATH` to it, and start:

```bash
docker compose --env-file .env -f docker-compose.yml pull
docker compose --env-file .env -f docker-compose.yml up -d
```

Mount the card before starting and restart the app when you change cards.

### 4. Open it

Browse to `http://localhost:18764` on the NAS (the port is bound to loopback).
Put an **HTTPS reverse proxy** in front of it for network access; keep the `Host`
header and disable buffering for live progress. Never expose it directly to the
internet.

Logs: `docker compose --env-file .env -f <compose file> logs -f`.

## Contributing

See [AGENTS.md](AGENTS.md) for architecture, safety rules and development notes.
