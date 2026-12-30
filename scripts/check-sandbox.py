"""Exercise Linux supervisor loss without touching GPUs or starting a miner."""

import os
import select
import subprocess
import sys
import time


def launch():
    # The child keeps stdout open. EOF proves that even the inner process
    # has exited, regardless of PID namespace mappings or PID reuse.
    worker = subprocess.Popen(
        [
            "/usr/bin/bwrap", "--unshare-all", "--new-session",
            "--die-with-parent", "--cap-drop", "ALL", "--clearenv",
            "--ro-bind", "/usr", "/usr", "--symlink", "/usr/lib", "/lib",
            "--symlink", "/usr/lib64", "/lib64", "--proc", "/proc",
            "--dev", "/dev", "/usr/bin/sh", "-c",
            "printf ready; exec /usr/bin/sleep 15",
        ],
        stdin=subprocess.DEVNULL,
    )
    sys.exit(worker.wait())


def check():
    with subprocess.Popen(
        [sys.executable, __file__, "--child"], stdout=subprocess.PIPE
    ) as supervisor:
        try:
            stream = supervisor.stdout
            if not select.select([stream], [], [], 5)[0] or os.read(stream.fileno(), 5) != b"ready":
                raise RuntimeError("sandbox startup failed")
            if select.select([stream], [], [], 0.2)[0]:
                raise RuntimeError("worker exited before supervisor loss")
            start = time.monotonic()
            supervisor.kill()
            supervisor.wait(timeout=2)
            if not select.select([stream], [], [], 2)[0] or os.read(stream.fileno(), 1):
                raise RuntimeError("sandbox survived supervisor loss")
            print(f"Worker pipe closed in {time.monotonic() - start:.3f}s")
        finally:
            if supervisor.poll() is None:
                supervisor.kill()


if __name__ == "__main__":
    if sys.argv[1:] == ["--child"]:
        launch()
    else:
        check()
