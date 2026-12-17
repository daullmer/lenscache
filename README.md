# Fuji SD NAS importer

**Work in progress: this repository is not yet a deployable service.** It does
not mount cards, import directories, provide a web interface, or delete files.
Do not use the copy primitive on irreplaceable files.

The initial Rust library copies a single file with bounded memory to a temporary
file, flushes it, checks SHA-256 hashes against the destination and a second
source read, and publishes it without replacing an existing destination.
Its caller must keep both directories trusted and attached. A verification
failure never intentionally deletes a source file. Verification is not a
substitute for a separate backup.

## Hardware observations

On the reported DXP4800 Plus running TrueNAS SCALE 25.10.8, the inserted card
appeared as an unmounted exFAT partition on a Genesys Logic USB reader
(`05e3:0749`), and an exFAT kernel module was present. A device name such as
`/dev/sde1` can change and must not be used as a persistent reader identity.
Other card filesystems and mounting behavior remain untested.

The intended approach is for the container to manage mounting. TrueNAS states
that containers cannot access host devices by default. This approach therefore
requires explicit elevated device and mount access; the narrowest workable
permissions and hot-plug behavior still need to be established on the actual
NAS. Do not deploy a privileged configuration until its access has been
reviewed. The intended selection is all regular files recursively under `DCIM`,
including RAW and video. Any deletion must remain separately and manually
confirmed after the entire selected import verifies.

References: [TrueNAS custom apps](https://apps.truenas.com/managing-apps/installing-custom-apps/)
and [Docker bind mounts](https://docs.docker.com/engine/storage/bind-mounts/).
