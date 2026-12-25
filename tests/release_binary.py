"""Start an unconfigured release binary without logging its one-time setup link."""

import os
import re
import subprocess
import sys
import tempfile
import time
from http.client import HTTPConnection
from pathlib import Path


def smoke(binary):
    with tempfile.TemporaryDirectory() as home:
        log = Path(home, "stdout")
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GITHUB_", "DASHBOARD_"))}
        env["FXCKBOT_CONFIG"] = str(Path(home, "config.json"))
        with log.open("wb") as output, subprocess.Popen(
            [binary], cwd=home, env=env, stdout=output
        ) as process:
            try:
                for _ in range(100):
                    if process.poll() is not None:
                        raise RuntimeError("binary exited before setup")
                    link = re.search(
                        rb"http://127\.0\.0\.1:3001(/setup\?token=[a-f0-9]{64})",
                        log.read_bytes(),
                    )
                    if link:
                        break
                    time.sleep(0.1)
                else:
                    raise RuntimeError("no setup link after 10 seconds")
                connection = HTTPConnection("127.0.0.1", 3001, timeout=5)
                connection.request("GET", link[1].decode())
                response = connection.getresponse()
                if response.status != 200 or b"/setup/backend" not in response.read():
                    raise RuntimeError("setup form not served")
                print(f"{binary.name}: setup form OK")
            finally:
                process.kill()


if __name__ == "__main__":
    smoke(Path(sys.argv[1]).resolve())
