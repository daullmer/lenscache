# Fuji SD NAS importer

An early, **read-only** importer and browser UI for Fujifilm cards. It copies
regular files under `DCIM` to the configured destination, verifies each copy
using SHA-256, and never overwrites an existing file. Jobs and errors are stored
in SQLite; a restart marks an unfinished job as interrupted. Completed files
remain in place after an error, and rerunning encounters an existing-file
conflict rather than silently replacing them.

**This is not yet a complete automatic SD-card appliance.** The app does not
mount or detect cards, automatically start imports, or delete or format files.
Card swaps and removal have not been tested on the NAS; do not remove or replace
the card during an import. Do not rely on this service as your only copy:
verification is not a substitute for a separate backup.

## Deployment

The workflow builds an `linux/amd64` image for pull requests and publishes
`ghcr.io/daullmer/fuji-sd-nas-importer:latest` on pushes to `main`. The
repository and image are intended to remain private; TrueNAS needs GHCR
credentials with permission to pull the package. `truenas-app.yaml` is an
example Compose configuration for TrueNAS **Install via YAML**, not a
ready-to-run configuration: set the source, destination and persistent database
host paths, supply `IMPORTER_PASSWORD`, and configure registry credentials.

- Set `IMPORTER_PASSWORD` to a unique, random secret of at least 16 characters
  without a colon. The HTTP Basic username is `admin`. Keep the password out of
  version control and use a deployment secret where available.
- The example only binds port 8080 to host loopback. Place an HTTPS reverse
  proxy on the same host in front of it. **Never send Basic credentials over
  unencrypted networks** or expose the app directly to the internet. Configure
  the proxy to preserve the `Host` header and support SSE without buffering.
- Provide a separately and already mounted card at the source host path, and
  keep it mounted for the entire job. The example mounts it read-only inside
  the container. A bind mount of an empty host directory does not detect a
  subsequently mounted card automatically; mount the card before starting the
  app and restart the app after changing cards.
- Use separate destination and database directories. The container runs as
  UID/GID `10001`; grant read access to the card and write access to the
  destination and database directories using TrueNAS dataset permissions.
  Source and destination must not overlap. Keep both trees trusted and do not
  modify them concurrently with an import.
- Environment variables `IMPORTER_SOURCE`, `IMPORTER_DESTINATION`,
  `IMPORTER_DATABASE`, and `IMPORTER_LISTEN` can override `/card`, `/photos`,
  `/data/importer.sqlite`, and `0.0.0.0:8080`, respectively. Paths and
  credentials are deployment settings, not editable in the UI.

## Hardware status

The reported DXP4800 Plus running TrueNAS SCALE 25.10.8 presented an unmounted
exFAT partition on a Genesys Logic USB reader (`05e3:0749`), and the exFAT
kernel module was present. A device path such as `/dev/sde1` is not a stable
reader identity. No on-device mount, permissions, hot-plug, or deletion behavior
has been verified. Container-managed mounting was selected for future work, but
its required device access and mount capabilities are not yet established.
The current example deliberately grants neither device access nor mount
privileges.

References: [TrueNAS custom apps](https://apps.truenas.com/managing-apps/installing-custom-apps/)
and [Docker bind mounts](https://docs.docker.com/engine/storage/bind-mounts/).
