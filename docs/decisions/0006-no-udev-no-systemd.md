# 0006: Our own init; no udev, no systemd

`tvos-init` mounts, starts the services listed in `services.toml` in order
and supervises them. Device nodes come from devtmpfs; nothing reacts to
them unless one of our services handles that device class. Filesystem
labels (`LABEL=data`) are resolved by init reading the ext4 superblock,
since there is no `/dev/disk/by-label`.
