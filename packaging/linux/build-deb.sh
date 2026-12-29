#!/bin/sh
# Build the default monitor and simulator without CUDA workers or maintainer scripts.
set -eu
cd "$(dirname "$0")/../.."
export LC_ALL=C
umask 022
for tool in cargo dpkg-deb dpkg-shlibdeps dpkg-architecture python3 strip sha256sum; do
    command -v "$tool" >/dev/null || { echo "Required tool missing: $tool" >&2; exit 1; }
done
target="$PWD/target"
out="$target/packages"
mkdir -p "$out"
stage=$(mktemp -d "$target/deb.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
root="$stage/package"
doc="$root/usr/share/doc/gpuharvest"
version=$(cargo metadata --locked --format-version=1 --no-deps | python3 -c '
import json, sys
print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "gpuharvest"))
')
arch=$(dpkg-architecture -qDEB_HOST_ARCH)
name="gpuharvest_${version}-1_$arch.deb"
cargo build --locked --release --no-default-features --target-dir "$target" -p gpuharvest
install -Dm755 -s "$target/release/gpuharvest" "$root/usr/bin/gpuharvest"
install -Dm644 packaging/linux/gpuharvest-monitor.service \
    "$root/usr/lib/systemd/user/gpuharvest-monitor.service"
install -Dm644 LICENSE "$doc/copyright"
install -m644 README.md SECURITY.md "$doc/"
install -d "$doc/docs" "$root/DEBIAN" "$stage/debian"
install -m644 docs/monitoring.md docs/linux.md docs/market.md docs/usage.md docs/cuda-trial.md "$doc/docs/"
cat > "$stage/debian/control" <<'CONTROL'
Source: gpuharvest
Section: utils
Priority: optional
Maintainer: GPUHarvest contributors <9427725+korranat9@users.noreply.github.com>

Package: gpuharvest
Architecture: any
Description: Local NVIDIA monitoring and GPU scheduling simulations
CONTROL
deps=$(cd "$stage" && dpkg-shlibdeps -O package/usr/bin/gpuharvest)
deps=${deps#shlibs:Depends=}
test -n "$deps"
cat > "$root/DEBIAN/control" <<CONTROL
Package: gpuharvest
Version: $version-1
Architecture: $arch
Section: utils
Priority: optional
Maintainer: GPUHarvest contributors <9427725+korranat9@users.noreply.github.com>
Homepage: https://github.com/korranat9/GPUHarvest
Depends: $deps
Description: Local NVIDIA monitoring and GPU scheduling simulations
 Includes a read-only dashboard, simulator, CLI and optional systemd user unit.
 Hardware monitoring requires the NVIDIA driver with NVML.
CONTROL
dpkg-deb --root-owner-group --build "$root" "$stage/$name"
dpkg-deb --extract "$stage/$name" "$stage/check"
bin="$stage/check/usr/bin/gpuharvest"
"$bin" doctor
"$bin" simulate >/dev/null
if "$bin" cuda-trial --help >/dev/null 2>&1; then
    echo "Refusing a package with CUDA execution support" >&2
    exit 1
fi
if "$bin" miner-bench --help >/dev/null 2>&1; then
    echo "Refusing a package with miner execution support" >&2
    exit 1
fi
"$bin" benchmark --replay examples/rigel-etchash.json >/dev/null
mv "$stage/$name" "$out/$name"
(cd "$out" && sha256sum "$name" > "$name.sha256" && sha256sum -c "$name.sha256")
printf 'Package: %s/%s\n' "$out" "$name"
