"""Local regression tests for the release shell steps (requires PyYAML)."""

import hashlib
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml


JOBS = yaml.safe_load(Path(".github/workflows/release.yml").read_text())["jobs"]
STUBS = """
gh() {
  echo "gh $2" >> "$RUNNER_TEMP/log"
  case "$2" in
    view) [[ "$STATE" != error ]] || return 1; echo "$STATE" ;;
    download) mkdir assets; cp binaries/* SHA256SUMS assets/ ;;
  esac
}
docker() { echo "docker $1" >> "$RUNNER_TEMP/log"; }
bash() { :; }
curl() {
  local url=${!#}
  local file=${url##*/}
  if [[ "$file" == SHA256SUMS ]]; then
    cp ../SHA256SUMS .
  elif [[ "$STATE" == swapped && "$file" == A.sha256 ]]; then
    cp ../binaries/B.sha256 "$file"
  else
    cp "../binaries/$file" .
  fi
}
"""


def simulate(job, state):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / "log").touch()
        binaries = root / "binaries"
        binaries.mkdir()
        for name in "ABCD":
            (binaries / name).write_text(name)
            digest = hashlib.sha256(name.encode()).hexdigest()
            (binaries / f"{name}.sha256").write_text(f"{digest}  {name}\n")
        for step in JOBS[job]["steps"]:
            if "run" not in step:
                continue
            result = subprocess.run(
                ["/bin/bash", "-eo", "pipefail", "-c", STUBS + step["run"]],
                cwd=root,
                env=dict(STATE=state, RUNNER_TEMP=directory, VERSION="v1.0.0",
                         GITHUB_REPOSITORY="mock/test", GITHUB_SERVER_URL="https://example.invalid"),
                capture_output=True,
            )
            if result.returncode:
                break
        return result.returncode, (root / "log").read_text()


class ReleaseTests(unittest.TestCase):
    def test_only_drafts_allow_writes(self):
        for job, write in (("image", "docker push"), ("publish", "gh upload")):
            for state in ("true", "false", "error"):
                with self.subTest(job=job, state=state):
                    status, log = simulate(job, state)
                    self.assertEqual(status == 0, state == "true")
                    self.assertEqual(write in log, state == "true")

    def test_public_checksum_files_belong_to_their_binary(self):
        self.assertEqual(simulate("verify", "ok")[0], 0)
        self.assertNotEqual(simulate("verify", "swapped")[0], 0)


if __name__ == "__main__":
    unittest.main()
