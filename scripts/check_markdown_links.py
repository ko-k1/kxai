"""Verify repository-local Markdown link targets and the headings they name."""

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
FENCE_PATTERN = re.compile(r"^(```|~~~).*?^\1[^\n]*$", re.MULTILINE | re.DOTALL)
HEADING_PATTERN = re.compile(r"^#{1,6}\s+(.+?)\s*$", re.MULTILINE)
INLINE_LINK = re.compile(r"\[([^\]]*)\]\([^)]*\)")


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


def local_target(source: Path, raw: str) -> tuple[Path, str] | None:
    """The file a link names and its #fragment, or None for a link that leaves the repository."""
    value = destination(raw)
    if not value or value.startswith("//"):
        return None

    parsed = urlsplit(value)
    if parsed.scheme:
        return None

    fragment = unquote(parsed.fragment)
    decoded = unquote(parsed.path)
    if not decoded:
        return (source, fragment) if fragment else None
    if decoded.startswith("/"):
        return ROOT / decoded.lstrip("/"), fragment
    return source.parent / decoded, fragment


def anchor(heading: str) -> str:
    """The fragment a Markdown renderer gives a heading: lower case, punctuation dropped, spaces to hyphens."""
    text = INLINE_LINK.sub(r"\1", heading).strip().lower()
    return re.sub(r"[^\w\- ]", "", text).replace(" ", "-")


def anchors(path: Path, cache: dict[Path, set[str]]) -> set[str]:
    """Every fragment `path` answers to; a repeated heading gets -1, -2, ... as renderers number them."""
    if path not in cache:
        found: set[str] = set()
        seen: dict[str, int] = {}
        for heading in HEADING_PATTERN.findall(FENCE_PATTERN.sub("", path.read_text(encoding="utf-8"))):
            name = anchor(heading)
            count = seen.get(name, 0)
            seen[name] = count + 1
            found.add(name if count == 0 else f"{name}-{count}")
        cache[path] = found
    return cache[path]


def without_code(text: str) -> str:
    """Blank out code so its contents are not read as links.

    Offsets and line numbers are unchanged, so reported lines stay accurate.
    """
    return CODE_PATTERN.sub(lambda match: re.sub(r"[^\n]", " ", match.group(0)), text)


def main() -> int:
    broken: list[str] = []
    checked_links = 0
    files = markdown_files()
    headings: dict[Path, set[str]] = {}

    for source in files:
        text = without_code(source.read_text(encoding="utf-8"))
        for match in LINK_PATTERN.finditer(text):
            link = local_target(source, match.group(1))
            if link is None:
                continue
            target, fragment = link
            checked_links += 1
            line = text.count("\n", 0, match.start()) + 1
            relative_source = source.relative_to(ROOT).as_posix()
            if not target.exists():
                broken.append(
                    f"{relative_source}:{line}: missing {match.group(1)!r}"
                )
            # WHY: a renamed heading leaves the file in place, so only the
            # fragment can show that the link now points at nothing.
            elif fragment and target.suffix == ".md" and fragment.lower() not in anchors(target, headings):
                broken.append(
                    f"{relative_source}:{line}: no heading #{fragment} in {match.group(1)!r}"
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
