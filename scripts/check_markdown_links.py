"""Verify repository-local Markdown link targets."""

from __future__ import annotations

import re
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit


ROOT = Path(__file__).resolve().parents[1]
SKIPPED_DIRECTORIES = {
    ".claude",
    ".git",
    ".opencode",
    ".rtk",
    "node_modules",
    "target",
}
LINK_PATTERN = re.compile(r"!?\[[^\]]*]\(([^)\n]+)\)")
# Fenced blocks and inline code spans hold literal text, never links.
CODE_PATTERN = re.compile(
    r"^(?P<fence>```|~~~).*?^(?P=fence)[^\n]*$|(?P<ticks>`+)[^\n]*?(?P=ticks)",
    re.MULTILINE | re.DOTALL,
)


def markdown_files() -> list[Path]:
    return sorted(
        path
        for path in ROOT.rglob("*.md")
        if not SKIPPED_DIRECTORIES.intersection(path.relative_to(ROOT).parts)
    )


def destination(raw: str) -> str:
    value = raw.strip()
    if value.startswith("<"):
        closing = value.find(">")
        return value[1:closing] if closing >= 0 else value[1:]
    return value.split(maxsplit=1)[0]


def local_target(source: Path, raw: str) -> Path | None:
    value = destination(raw)
    if not value or value.startswith(("#", "//")):
        return None

    parsed = urlsplit(value)
    if parsed.scheme:
        return None

    decoded = unquote(parsed.path)
    if not decoded:
        return None
    if decoded.startswith("/"):
        return ROOT / decoded.lstrip("/")
    return source.parent / decoded


def without_code(text: str) -> str:
    """Blank out code so its contents are not read as links.

    Offsets and line numbers are unchanged, so reported lines stay accurate.
    """
    return CODE_PATTERN.sub(lambda match: re.sub(r"[^\n]", " ", match.group(0)), text)


def main() -> int:
    broken: list[str] = []
    checked_links = 0
    files = markdown_files()

    for source in files:
        text = without_code(source.read_text(encoding="utf-8"))
        for match in LINK_PATTERN.finditer(text):
            target = local_target(source, match.group(1))
            if target is None:
                continue
            checked_links += 1
            if not target.exists():
                line = text.count("\n", 0, match.start()) + 1
                relative_source = source.relative_to(ROOT).as_posix()
                broken.append(
                    f"{relative_source}:{line}: missing {match.group(1)!r}"
                )

    if broken:
        print("\n".join(broken), file=sys.stderr)
        print(
            f"{len(broken)} broken local link(s) across {len(files)} Markdown files",
            file=sys.stderr,
        )
        return 1

    print(
        f"checked {checked_links} local links across {len(files)} Markdown files"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
