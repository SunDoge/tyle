"""Render one workspace release from the Keep a Changelog file."""

import sys
from pathlib import Path


def release_notes(changelog: str, version: str) -> str:
    heading = f"## [{version}]"
    section = []
    for line in changelog.splitlines():
        if section and line.startswith("## "):
            break
        if section or line.startswith(heading):
            section.append(line)
    if not any(line.strip() for line in section[1:]):
        raise SystemExit(f"Missing or empty CHANGELOG.md section for {version}")
    return "\n".join(section).strip()


if __name__ == "__main__":
    print(release_notes(Path("CHANGELOG.md").read_text(encoding="utf-8"), sys.argv[1]))
    print("""
---

Review CHANGELOG.md and the workspace versions before merging.
Merging creates a shared Git tag and a GitHub Release with notes from CHANGELOG.md.
No registry packages or binary assets are uploaded.""")
