"""Build a source-only archive from explicit inputs, without personal runtime data."""

from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
INCLUDE = [
    "LICENSE",
    "docs/quickstart-v3.md",
    "desktop/Cargo.toml",
    "desktop/Cargo.lock",
    "desktop/build.rs",
    "desktop/tauri.conf.json",
    "desktop/src/*.rs",
    "desktop/src/resume_import.py",
    "desktop/src/resume_online.js",
    "desktop/src/resume_layout.js",
    "desktop/src/outreach_modal.js",
    "desktop/src/site_search.js",
    "desktop/src/chat_draft.js",
    "desktop/src/boss_intro.js",
    "desktop/src/*.cjs",
    "desktop/examples/*.rs",
    "desktop/.gitignore",
    "docs/compact-cli.md",
    "scripts/update_quick.ps1",
    "desktop/src/bin/*.rs",
    "desktop/ui/*.html",
    "desktop/ui/*.css",
    "desktop/ui/*.js",
    "desktop/ui/*.svg",
    "desktop/icons/icon.ico",
    "desktop/icons/icon.png",
    "extension/manifest.json",
    "extension/action.js",
    "extension/background.js",
    "extension/boss.js",
    "extension/content.js",
    "extension/conversation.js",
    "extension/floating.js",
    "extension/panel.css",
    "extension/panel.html",
    "extension/panel.js",
    "extension/platforms.js",
    "extension/popup.css",
    "extension/popup.html",
    "extension/popup.js",
    "extension/scout.js",
    "extension/tests/action.test.js",
    "extension/tests/boss.test.js",
    "extension/tests/content.test.js",
    "extension/tests/platforms.test.js",
    "extension/tests/popup.test.js",
    "extension/tests/scout.test.js",
    "scripts/conversation.test.js",
    "security-tests/untrusted-job-content.html",
    "scripts/register-browser.ps1",
    "docs/portable-v3.md",
    "docs/portable-assistants.md",
    "scripts/portable_v3.py",
    "desktop/src/ego.mjs",
    "scripts/ego_status.py",
    "scripts/test_chat_draft.py",
    "native_host/bridge/Cargo.toml",
    "native_host/bridge/Cargo.lock",
    "native_host/bridge/prompt.txt",
    "native_host/bridge/src/*.rs",
]


def main():
    path = ROOT / "desktop/build/CareerMatrix-3.0-source.zip"
    path.parent.mkdir(parents=True, exist_ok=True)
    files = {}
    for pattern in INCLUDE:
        matched = sorted(ROOT.glob(pattern))
        if not matched:
            raise ValueError(pattern)
        for file in matched:
            relative = file.relative_to(ROOT).as_posix()
            if (
                file.is_symlink()
                or not file.resolve().is_relative_to(ROOT)
                or ".env" in relative
            ):
                raise ValueError(relative)
            data = file.read_bytes()
            if file.suffix not in {".ico", ".png"}:
                content = data.decode("utf-8-sig")
                if any(v in content for v in (str(Path.home()), str(ROOT))):
                    raise ValueError("Local path in " + relative)
            files["README.md" if relative == "docs/quickstart-v3.md" else relative] = (
                data
            )
    files[".gitignore"] = (
        b"/data/\n/output/\n**/target/\n/desktop/build/\n/desktop/gen/\n*.log\n.env*\n"
    )
    with ZipFile(path, "w", compression=ZIP_DEFLATED) as archive:
        for name, blob in files.items():
            archive.writestr("CareerMatrix-3.0/" + name, blob)
    with ZipFile(path) as archive:
        if archive.testzip() or len(archive.namelist()) != len(files):
            raise ValueError("Archive integrity")
    print(path, len(files), path.stat().st_size)


if __name__ == "__main__":
    main()
