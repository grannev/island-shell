#!/bin/sh
# Run manually: sudo sh scripts/06-npu.sh
# The NPU (Intel Core Ultra "AI Boost", NPU 3720 on Meteor Lake) for the
# island's voice input:
#   1. Packages from Debian: the oneAPI Level Zero loader (libze1), oneTBB
#      (the NPU compiler links it) and wtype (types recognised text into the
#      focused window through the virtual-keyboard protocol).
#   2. Intel's user-space NPU driver (Level Zero NPU backend, the NPU
#      compiler and newer firmware in /lib/firmware/updates) from the
#      GitHub release built for Ubuntu 24.04 (glibc 2.39; Debian 13 has
#      2.41), checked against a pinned SHA-256. The kernel side (intel_vpu)
#      is already in Debian's kernel.
#   3. Your user joins the `render` group, which owns /dev/accel/accel0.
#      Log out and back in (or reboot) afterwards; a reboot also loads the
#      newer firmware.
# Every step is skipped when already done, so the script can run again.
set -eu
if [ "$(id -u)" -ne 0 ]; then
    echo 'Run with sudo: sudo sh scripts/06-npu.sh' >&2
    exit 1
fi
USER_NAME=${SUDO_USER:?run through sudo so the right user joins render}

VERSION=1.38.0
BUILD=20260910-34487311128
TARBALL=linux-npu-driver-v$VERSION.$BUILD-ubuntu2404.tar.gz
SHA256=1efcd4b60c22abee751d8f2705962cbcc2a569de45c7e0e670cf08afbfcdc1d2
URL=https://github.com/intel/linux-npu-driver/releases/download/v$VERSION/$TARBALL

# --- 1. Debian packages ------------------------------------------------------
need=""
for pkg in libze1 libtbb12 wtype; do
    dpkg-query -W -f '${Status}' "$pkg" 2>/dev/null | grep -q 'ok installed' || need="$need $pkg"
done
if [ -n "$need" ]; then
    echo "Installing:$need"
    apt-get update
    # shellcheck disable=SC2086
    apt-get install -y $need
fi

# --- 2. Intel NPU user-space driver -------------------------------------------
installed=$(dpkg-query -W -f '${Version}' intel-level-zero-npu 2>/dev/null || true)
case "$installed" in
    "$VERSION".*) echo "NPU driver $installed already installed" ;;
    *)
        tmp=$(mktemp -d)
        trap 'rm -rf "$tmp"' EXIT
        echo "Downloading $TARBALL"
        curl -fL --retry 3 -o "$tmp/$TARBALL" "$URL"
        echo "$SHA256  $tmp/$TARBALL" | sha256sum -c -
        tar xzf "$tmp/$TARBALL" -C "$tmp"
        dpkg -i "$tmp"/intel-fw-npu_*.deb "$tmp"/intel-level-zero-npu_*.deb "$tmp"/intel-driver-compiler-npu_*.deb
        ;;
esac

# --- 3. Access to /dev/accel/accel0 -------------------------------------------
if id -nG "$USER_NAME" | tr ' ' '\n' | grep -qx render; then
    echo "$USER_NAME is already in render"
else
    usermod -aG render "$USER_NAME"
    echo "$USER_NAME added to render: log out and back in (or reboot)"
fi

echo 'Done. Reboot so the new NPU firmware loads and the group applies.'
