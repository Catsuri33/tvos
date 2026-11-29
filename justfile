# TV OS tasks. `just --list` shows them all.

export BR2_DL_DIR := justfile_directory() / "dl"
br := "make -C buildroot BR2_EXTERNAL=" + justfile_directory() / "external"
run_dir := env_var_or_default("XDG_RUNTIME_DIR", "/tmp") / "tvos"

default:
    @just --list

# Unit tests for the whole Rust workspace.
test:
    cd src && cargo test --workspace

# Build the userspace for this PC (desktop backend included).
build:
    cd src && cargo build --workspace

# Run every service on this PC: shell in a window, daemons observe-only.
run-desktop: build
    mkdir -p {{run_dir}} target-data
    TVOS_RUN_DIR={{run_dir}} TVOS_DATA_DIR={{justfile_directory()}}/target-data \
    TVOS_POLICY_DIR={{justfile_directory()}}/policy \
        src/target/debug/tvos-init --config tools/dev-services.toml

# Render UI screenshots headlessly (no services) into shots/.
screenshots: build
    mkdir -p shots
    TVOS_POLICY_DIR=policy TVOS_DATA_DIR=target-data TVOS_RUN_DIR={{run_dir}} \
    src/target/debug/tvos-shell --backend headless --script \
      "shot:shots/splash.png boot shot:shots/home.png menu shot:shots/quick.png back \
       up up up right right ok shot:shots/settings.png"

# Configure a board's Buildroot output directory: qemu, amd, intel, or a
# development variant (amd-dev, intel-dev).
configure board="qemu":
    tools/configure.sh {{board}}

# Build a board image (configures it first if needed).
image board="qemu":
    test -f output/{{board}}/.config || just configure {{board}}
    make -C output/{{board}}

# Rebuild only the TV OS userspace into an existing image.
image-userspace board="qemu":
    make -C output/{{board}} tvos-rebuild all

# Regenerate a board's full kernel config from its fragment.
kernel-config board="qemu":
    tools/kernel-config.sh {{board}} $(ls -d output/*/build/linux-[0-9]* | head -1)

# Boot the QEMU image in a window.
run-qemu:
    output/qemu/images/run-qemu.sh

# Copy the QEMU image to libvirt and define the 'tvos' VM for virt-manager.
libvirt:
    tools/libvirt-install.sh

# Boot headless, drive it with remote keys, check it, keep screenshots.
smoke:
    tools/qemu-smoke.py output/qemu/images shots/qemu

# Boot a UEFI board image (amd, intel, intel-dev, ...) from an emulated USB
# stick under OVMF and check it.
efi-test board="intel":
    tools/efi-boot-test.py {{board}} shots/{{board}}

# Development images (logs on screen and saved on the data partition):
# `just image intel-dev`, `just flash intel-dev /dev/sdX`.

# Write a board image to a disk, e.g. `just flash amd /dev/sdX`.
flash board device:
    tools/flash.sh output/{{board}}/images/disk.img {{device}}
