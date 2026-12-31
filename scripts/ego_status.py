"""Optional read-only status for an existing Ego Lite task space."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def status(name):
    with tempfile.TemporaryDirectory() as temp:
        script = Path(temp) / "read.mjs"
        source = "const request=" + json.dumps({"name": name}) + ";\n"
        for part in ["extension/platforms.js", "desktop/src/ego.mjs"]:
            source += (ROOT / part).read_text(encoding="utf-8-sig") + "\n"
        script.write_text(source, encoding="utf-8")
        result = subprocess.run(
            ["ego-browser", "nodejs", "-e", "await import(" + json.dumps(script.as_uri()) + ")"],
            capture_output=True, timeout=30, check=True,
        )
    for line in result.stdout.decode("utf-8").splitlines():
        if line.startswith("CM3_RESULT"):
            state = json.loads(line[10:])["state"]
            if state in {"authenticated", "guest", "verification", "unknown", "unavailable"}:
                return {"state": state}
    return {"state": "unknown"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("space")
    print(json.dumps(status(parser.parse_args().space)))
