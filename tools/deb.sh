#!/bin/bash
# Build a package for Debian, Ubuntu and Pop!_OS: tools/deb.sh [OUT-FOLDER]
# It runs on the release it is built on and later ones. Needs dpkg-dev,
# libxkbcommon-dev, Python and Rust.
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(realpath -m "${1:-target/deb}")
id=io.github.felixarvid2.Loriner
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
# The same source gives the same package.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH

cargo build --release --locked

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pkg=$work/pkg
data=crates/app/data
doc=$pkg/usr/share/doc/loriner
install -Dm755 target/release/loriner "$pkg/usr/bin/loriner"
install -Dm644 "$data/$id.desktop" -t "$pkg/usr/share/applications"
install -Dm644 "$data/$id.metainfo.xml" -t "$pkg/usr/share/metainfo"
install -Dm644 "$data/$id.svg" -t "$pkg/usr/share/icons/hicolor/scalable/apps"
install -Dm644 "$data/loriner-agents.service" -t "$pkg/usr/lib/systemd/user"
install -Dm644 README.md README.sv.md -t "$doc"
install -Dm644 LICENSE "$doc/copyright"
python3 tools/licenses.py | gzip -9n > "$doc/THIRD-PARTY.gz"
chmod 644 "$doc/THIRD-PARTY.gz"

# What it is linked to. The rest is opened at run time: Wayland or X11.
mkdir "$work/debian"
touch "$work/debian/control"
linked=$(cd "$work" && dpkg-shlibdeps -O -e pkg/usr/bin/loriner | sed 's/^shlibs:Depends=//')

mkdir "$pkg/DEBIAN"
cat > "$pkg/DEBIAN/control" <<EOF
Package: loriner
Version: $version
Architecture: $arch
Maintainer: felixarvid2 <felixarvid2@users.noreply.github.com>
Installed-Size: $(du -sk --apparent-size "$pkg/usr" | cut -f1)
Depends: $linked, libwayland-client0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcb1, libxi6, xdg-utils
Recommends: fonts-open-sans | fonts-noto-core, git, xdg-desktop-portal
Suggests: chromium | chromium-browser | google-chrome-stable
Section: devel
Priority: optional
Homepage: https://github.com/felixarvid2/rust-harness
Description: AI agent for Linux with an app of its own
 Loriner lets an AI model work in a folder: it reads, writes and runs
 commands, and asks before anything is changed. Sign in with Claude, ChatGPT
 or Google, use an API key, or a model on your own computer. Standing agents
 have tasks and times of their own.
EOF
(cd "$pkg" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$pkg/DEBIAN/md5sums"

mkdir -p "$out"
dpkg-deb --root-owner-group -Zxz --build "$pkg" "$out/loriner_${version}_$arch.deb"
