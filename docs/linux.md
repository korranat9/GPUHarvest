# Linux preview

The Debian package includes the simulator, the NVIDIA dashboard and read-only setup guidance. It ships an optional systemd user service for the monitor. Installation starts no processes. The package contains no CUDA worker or miner. It can [read miner statistics and compare market quotes](market.md).

## Build a package

Use a native Debian or Ubuntu environment with the pinned Rust toolchain, a C compiler, CMake, GNU coreutils, Python 3, binutils and dpkg-dev. Build on the target distribution as an ordinary user.

```sh
./packaging/linux/build-deb.sh
cd target/packages
sha256sum -c gpuharvest_*.deb.sha256
```

The script builds an optimized binary, resolves shared library dependencies, extracts the package, checks the simulator and confirms that CUDA execution is absent. The checksum detects accidental changes. Local builds are unsigned. Install only packages from a trusted source. The generated filename includes the package version and native Debian architecture.

## Run without installing

To try one package without system changes, extract it to a new directory. Adjust the filename for your build.

```sh
preview=$(mktemp -d)
dpkg-deb -x ./gpuharvest_0.1.0-1_amd64.deb "$preview"
"$preview/usr/bin/gpuharvest" setup
"$preview/usr/bin/gpuharvest" monitor
```

Open [the local dashboard](http://127.0.0.1:8787/) and stop it with Ctrl+C. Use the [SSH forwarding guide](monitoring.md) for a remote host.

## Install and start manually

```sh
sudo apt install ./gpuharvest_0.1.0-1_amd64.deb
gpuharvest setup
gpuharvest monitor
```

The setup check lists visible GPUs, driver version, health, client counts and suggested next steps without recording consent or printing hardware IDs. If NVML is unavailable, run `gpuharvest doctor` and `gpuharvest simulate` offline. Use `gpuharvest serve` for the simulation viewer. The default port is shared with the monitor, so run one server at a time or choose another port.

## Optional monitor service

Stop any foreground server on port 8787 first. The following commands run as your ordinary user. The first start is limited to the current user session.

```sh
systemctl --user daemon-reload
systemctl --user start gpuharvest-monitor.service
systemctl --user status gpuharvest-monitor.service
```

Closing the browser leaves monitoring active. To request startup at user login, explicitly run `systemctl --user enable gpuharvest-monitor.service`. Availability after logout depends on the host's user session policy. The unit never launches jobs. Use `journalctl --user -u gpuharvest-monitor.service` to check startup errors.

## Stop and remove

If you used the service, disable it before removing the package.

```sh
systemctl --user disable --now gpuharvest-monitor.service
sudo apt remove gpuharvest
systemctl --user daemon-reload
```

Removal preserves user-created simulator journals and any local trial state.
