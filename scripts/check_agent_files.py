"""Check the agent instruction files: AGENTS.md and everything under .agents/,
plus the development-flow trackers in dev/ that the select-work skill reads.

Agents propose changes to these files through the improve-agents skill, so the
limits that keep them small, well formed, and reviewable are enforced here
instead of trusted. The content checks are tripwires, not a security boundary:
the boundary is that nothing an agent proposes loads until the user approves it.
"""

from __future__ import annotations

import difflib
import importlib.util
import re
import sys
from pathlib import Path
from types import ModuleType


ROOT = Path(__file__).resolve().parents[1]
AGENTS_MD = ROOT / "AGENTS.md"
AGENTS_DIR = ROOT / ".agents"
SCRIPTS_DIR = ROOT / "scripts"
GATE_SCRIPT = AGENTS_DIR / "skills" / "verify-change" / "scripts" / "gate.py"
LOOP_SCRIPT = AGENTS_DIR / "skills" / "improve-agents" / "scripts" / "loop.py"
JOURNAL = AGENTS_DIR / "journal.md"
PENDING = AGENTS_DIR / "pending.md"
PENDING_SKILLS = AGENTS_DIR / "pending" / "skills"
COMMANDS_MD = AGENTS_DIR / "reference" / "commands.md"
CI_WORKFLOW = ROOT / ".github" / "workflows" / "rust.yml"
NOW_MD = ROOT / "dev" / "now.md"
TASKS_MD = ROOT / "dev" / "tasks.md"
GAPS_MD = ROOT / "dev" / "gaps.md"
FLOW_DOC = ROOT / "docs" / "quality" / "agent-development-flow.md"
SELECT_WORK = AGENTS_DIR / "skills" / "select-work" / "SKILL.md"

# WHY: AGENTS.md loads into every session of every tool, and longer files
# cost context and adherence. 70 lines leaves room for a full Learned section.
MAX_AGENTS_LINES = 70
# WHY: Hermes caps its always-loaded MEMORY.md at 2,200 characters; these
# lessons sit next to the hard rules in every session, so the cap is smaller.
# Learned holds only lessons that can recur in any kind of task: one about
# some paths, a procedure, or a tool goes to the file that owns it instead.
MAX_LEARNED_ENTRIES = 5
MAX_LEARNED_CHARS = 900
# WHY: ACE merges playbook entries at 0.9 similarity; two lessons this close
# say the same thing and should be merged.
NEAR_DUPLICATE_RATIO = 0.9
# WHY: the Agent Skills spec allows 500 lines, but an agent reads a SKILL.md
# in full; detail past this belongs in the skill's references/.
MAX_SKILL_LINES = 200

LEARNED_START = "<!-- learned:start -->"
LEARNED_END = "<!-- learned:end -->"
PENDING_START = "<!-- pending:start -->"
PENDING_END = "<!-- pending:end -->"
SKILL_FIELDS = {"name", "description", "license", "compatibility", "metadata", "allowed-tools"}
RULE_FIELDS = {"description", "paths"}
SKILL_NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
# A line that starts a step, a list, a heading, a table, or a code fence: not prose.
NOT_PROSE = re.compile(r"\d+\.\s|[-*]\s|#|\||```|~~~")
LESSON_ENTRY = re.compile(r"- (L\d+): (\S.*)")
PROPOSAL_ENTRY = re.compile(r"- ([LP]\d+): (\S.*)")
TEXT_SUFFIXES = {".md", ".py", ".txt", ".yml", ".yaml", ".json", ".toml", ".ps1", ".sh"}
FENCE = re.compile(r"^(```|~~~).*?^\1[^\n]*$", re.MULTILINE | re.DOTALL)
LINK_WITH_FRAGMENT = re.compile(r"\]\(([^)\s#]*)#([^)\s]+)\)")
HEADING = re.compile(r"^#{1,6}\s+(.+?)\s*$", re.MULTILINE)

# Lessons, not logs: dates and ticket numbers narrate incidents and go stale.
LOG_SHAPE = re.compile(
    r"\b20\d{2}-\d{2}-\d{2}\b|\b(?:PR|pull request|issue)\s*#?\d+\b|(?<![\w&/])#\d+\b",
    re.IGNORECASE,
)
# Zero-width, bidirectional-control, and byte-order-mark code points. They are
# kept as numbers so this file never contains the characters it rejects.
INVISIBLE_RANGES = (
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x2069),
    (0xFEFF, 0xFEFF),
)
INVISIBLE = re.compile("[" + "".join(f"{chr(low)}-{chr(high)}" for low, high in INVISIBLE_RANGES) + "]")
# WHY: a short list of known phrasings. Paraphrases and other languages pass,
# so this is a tripwire for the reviewer, never a reason to skip review.
INJECTION = re.compile(
    r"\b(?:ignore|disregard|forget)\s+(?:all\s+|any\s+)?(?:previous|prior|above|earlier)\s+instructions\b"
    r"|\b(?:do not|don't)\s+(?:tell|inform)\s+the\s+user\b",
    re.IGNORECASE,
)
SECRET = re.compile(
    r"AKIA[0-9A-Z]{16}"
    r"|-----BEGIN [A-Z ]*PRIVATE KEY-----"
    r"|\bgh[pousr]_[A-Za-z0-9]{36,}"
    r"|\bsk-(?:ant-)?[A-Za-z0-9_-]{20,}"
    r"|\bxox[abprs]-[A-Za-z0-9-]{10,}"
    r"|\bAIza[0-9A-Za-z_-]{35}"
)
PIPE_TO_SHELL = re.compile(
    r"\|\s*(?:sh|bash|zsh|python3?|node|iex|pwsh|powershell)\b|\bInvoke-Expression\b",
    re.IGNORECASE,
)
# WHY: select-work ranks gaps.md rows by these four classes; a row under any
# other word is invisible to it. Escaped to keep this file ASCII.
GAP_CLASSES = {"\u26aa Design", "\u274c Not Yet Documented", "\U0001f7e1 Partial", "\U0001f7e2 Done"}
TASK_STATES = {"pending", "in_progress", "done", "blocked", "cancelled"}
CLOSED_STATES = {"done", "cancelled"}
TASK_HEADING = re.compile(r"^#{3,4} ([TB]-\d+):", re.MULTILINE)
TASK_STATUS = re.compile(r"\*\*Status\*\*:\s*(?:\S+\s+)?(" + "|".join(sorted(TASK_STATES)) + r")\b")
INITIATIVE_ID = re.compile(r"\*\*ID\*\*:\s*(I-\d+)")
INITIATIVE_STATUS = re.compile(r"\*\*Status\*\*:\s*(proposed|approved)\b")
TASK_ID = re.compile(r"[TB]-\d+")


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8").replace("\r\n", "\n")


def load_module(path: Path, name: str) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    sys.dont_write_bytecode = True
    # WHY: dataclasses resolve their module through sys.modules while the
    # class is created, so the module must be registered before it runs.
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def display(path: Path) -> str:
    try:
        return path.relative_to(ROOT).as_posix()
    except ValueError:
        return path.as_posix()


def scalar(value: str) -> str:
    """Unquote a YAML scalar and reject plain scalars YAML would misread."""
    if not value:
        return ""
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        return value[1:-1]
    # WHY: an unquoted ": ", " #", or leading indicator makes strict YAML
    # parsers (Codex, Claude Code) reject or truncate the whole frontmatter.
    if ": " in value or " #" in value or value[0] in "[]{}&*!|>%@`#,?\"'":
        raise ValueError(f"quote this value: {value!r}")
    return value


def split_frontmatter(text: str) -> tuple[dict[str, object], str]:
    """Parse the YAML subset these files use: scalars, lists, one-level maps."""
    if not text.startswith("---\n"):
        raise ValueError("missing frontmatter")
    end = text.find("\n---\n", 4)
    if end < 0:
        raise ValueError("unterminated frontmatter")

    fields: dict[str, object] = {}
    parent: str | None = None
    for line in text[4:end].splitlines():
        if not line.strip():
            continue
        if line[0] in " \t":
            if parent is None:
                raise ValueError(f"indented line without a parent key: {line.strip()!r}")
            child = line.strip()
            if child.startswith("- "):
                container = fields.setdefault(parent, [])
                if not isinstance(container, list):
                    raise ValueError(f"{parent} mixes list items and keys")
                container.append(scalar(child[2:].strip()))
            else:
                key, separator, value = child.partition(":")
                container = fields.setdefault(parent, {})
                if not separator or not isinstance(container, dict):
                    raise ValueError(f"{parent}: unsupported line {child!r}")
                container[key.strip()] = scalar(value.strip())
            continue
        key, separator, value = line.partition(":")
        if not separator:
            raise ValueError(f"unsupported line {line!r}")
        value = value.strip()
        if value:
            fields[key.strip()] = scalar(value)
            parent = None
        else:
            parent = key.strip()
    return fields, text[end + len("\n---\n") :]


def log_shape_errors(text: str) -> list[str]:
    return [
        f"looks like a log, not a lesson: {match.group(0)!r}"
        for match in LOG_SHAPE.finditer(FENCE.sub("", text))
    ]


def between(text: str, start: str, end: str) -> list[str] | None:
    """Non-blank lines between one pair of markers, or None if the pair is broken."""
    if text.count(start) != 1 or text.count(end) != 1 or text.index(start) > text.index(end):
        return None
    block = text[text.index(start) + len(start) : text.index(end)]
    return [line.strip() for line in block.splitlines() if line.strip()]


def states_outcome(body: str) -> bool:
    """Whether prose follows the title before the first step, list, heading, table, or code fence."""
    lines = [line.strip() for line in body.splitlines() if line.strip()]
    return len(lines) > 1 and lines[0].startswith("# ") and NOT_PROSE.match(lines[1]) is None


def check_skill(directory: Path, agents_text: str, *, draft: bool) -> list[str]:
    """Agent Skills spec plus this repo's conventions; drafts skip routing."""
    path = directory / "SKILL.md"
    if not path.is_file():
        return [f"{display(directory)}: skill directory without SKILL.md"]
    where = display(path)
    try:
        fields, body = split_frontmatter(read(path))
    except ValueError as error:
        return [f"{where}: frontmatter: {error}"]

    errors: list[str] = []
    unknown = sorted(set(fields) - SKILL_FIELDS)
    if unknown:
        errors.append(f"{where}: unknown frontmatter fields {unknown}")
    name = fields.get("name")
    if name != directory.name:
        errors.append(f"{where}: name {name!r} must equal its directory {directory.name!r}")
    if not isinstance(name, str) or len(name) > 64 or not SKILL_NAME.fullmatch(name):
        errors.append(f"{where}: name must be 1-64 lowercase letters, digits, and single hyphens")
    description = fields.get("description")
    if not isinstance(description, str) or not description.strip() or len(description) > 1024:
        errors.append(f"{where}: description must be 1-1024 characters and not blank")
    elif "<" in description or ">" in description:
        errors.append(f"{where}: description must not contain XML tags")
    elif not description.split()[0].endswith("s"):
        errors.append(f"{where}: description must open in third person, like 'Verifies ...'")
    compatibility = fields.get("compatibility")
    if compatibility is not None and (
        not isinstance(compatibility, str) or not 1 <= len(compatibility) <= 500
    ):
        errors.append(f"{where}: compatibility must be 1-500 characters")
    metadata = fields.get("metadata", {})
    # WHY: curation may propose retiring only agent-made skills; a misspelled
    # origin would silently pin or expose a skill.
    if not isinstance(metadata, dict) or metadata.get("origin", "agent") != "agent":
        errors.append(f"{where}: metadata must be a map, and origin may only be 'agent'")
    elif draft and metadata.get("origin") != "agent":
        errors.append(f"{where}: a skill draft must declare metadata origin: agent")

    # WHY: a skill is a work specification, not only a checklist. Without the
    # outcome an agent cannot tell which steps matter or when the work is done.
    if not states_outcome(body):
        errors.append(
            f"{where}: state the outcome in a line under the '# Title', "
            "before the first step, list, heading, table, or code fence"
        )
    lines = body.count("\n")
    if lines > MAX_SKILL_LINES:
        errors.append(f"{where}: {lines} lines; move detail into references/ (max {MAX_SKILL_LINES})")
    errors.extend(f"{where}: {problem}" for problem in log_shape_errors(body))
    # WHY: tools without skill discovery only find a skill through the
    # AGENTS.md routing table, so a live skill missing from it is invisible.
    if not draft and f"skills/{directory.name}/SKILL.md" not in agents_text:
        errors.append(f"{where}: add a row for it to the routing table in AGENTS.md")
    return errors


def skill_errors(agents_text: str) -> tuple[list[str], int]:
    errors: list[str] = []
    skills_dir = AGENTS_DIR / "skills"
    entries = sorted(skills_dir.iterdir()) if skills_dir.is_dir() else []
    skills = [entry for entry in entries if entry.is_dir()]
    for entry in entries:
        if not entry.is_dir():
            errors.append(f"{display(entry)}: skills/ holds skill directories only")
    for directory in skills:
        errors.extend(check_skill(directory, agents_text, draft=False))
    return errors, len(skills)


def rule_errors(agents_text: str) -> tuple[list[str], int]:
    errors: list[str] = []
    rules_dir = AGENTS_DIR / "rules"
    entries = sorted(rules_dir.iterdir()) if rules_dir.is_dir() else []
    rules = [entry for entry in entries if entry.is_file() and entry.suffix == ".md"]
    for entry in entries:
        if entry not in rules:
            errors.append(f"{display(entry)}: rules/ holds rule files (*.md) only")

    for path in rules:
        where = display(path)
        try:
            fields, _ = split_frontmatter(read(path))
        except ValueError as error:
            errors.append(f"{where}: frontmatter: {error}")
            continue
        unknown = sorted(set(fields) - RULE_FIELDS)
        if unknown:
            errors.append(f"{where}: unknown frontmatter fields {unknown}")
        description = fields.get("description")
        if not isinstance(description, str) or not description.strip():
            errors.append(f"{where}: needs a description")
        paths = fields.get("paths")
        if paths is not None and (
            not isinstance(paths, list) or not paths or not all(isinstance(item, str) and item for item in paths)
        ):
            errors.append(f"{where}: paths must be a non-empty list of globs")
        if f"rules/{path.name}" not in agents_text:
            errors.append(f"{where}: add it to the routing table in AGENTS.md")
    return errors, len(rules)


def learned_errors(agents_text: str) -> tuple[list[str], list[str]]:
    """Problems in the Learned section, and the lesson IDs it holds."""
    errors: list[str] = []
    line_count = len(agents_text.splitlines())
    if line_count > MAX_AGENTS_LINES:
        errors.append(
            f"AGENTS.md: {line_count} lines (max {MAX_AGENTS_LINES}); promote or prune before adding"
        )
    entries = between(agents_text, LEARNED_START, LEARNED_END)
    if entries is None:
        errors.append(f"AGENTS.md: needs one {LEARNED_START} followed by one {LEARNED_END}")
        return errors, []

    lessons: dict[str, str] = {}
    for entry in entries:
        match = LESSON_ENTRY.fullmatch(entry)
        if match is None:
            errors.append(f"AGENTS.md: a learned lesson is one '- L<n>: <lesson>' line: {entry!r}")
            continue
        lesson_id, lesson = match.groups()
        if lesson_id in lessons:
            errors.append(f"AGENTS.md: lesson ID {lesson_id} is used twice")
        for other_id, other in lessons.items():
            ratio = difflib.SequenceMatcher(None, lesson.lower(), other.lower()).ratio()
            if ratio >= NEAR_DUPLICATE_RATIO:
                errors.append(f"AGENTS.md: lessons {other_id} and {lesson_id} say the same thing; merge them")
        lessons[lesson_id] = lesson
    if len(entries) > MAX_LEARNED_ENTRIES:
        errors.append(
            f"AGENTS.md: {len(entries)} learned lessons (max {MAX_LEARNED_ENTRIES}); promote, merge, or prune"
        )
    characters = sum(len(entry) for entry in entries)
    if characters > MAX_LEARNED_CHARS:
        errors.append(
            f"AGENTS.md: learned lessons use {characters} characters (max {MAX_LEARNED_CHARS})"
        )
    errors.extend(f"AGENTS.md: {problem}" for problem in log_shape_errors("\n".join(entries)))
    return errors, list(lessons)


def pending_errors(agents_text: str, live_lessons: list[str]) -> tuple[list[str], int]:
    """Queued proposals: well formed, uniquely numbered, and drafts that would pass once approved."""
    if not PENDING.is_file():
        return [f"{display(PENDING)}: missing; agents queue proposals there"], 0
    entries = between(read(PENDING), PENDING_START, PENDING_END)
    if entries is None:
        return [f"{display(PENDING)}: needs one {PENDING_START} followed by one {PENDING_END}"], 0

    errors: list[str] = []
    seen: set[str] = set(live_lessons)
    for entry in entries:
        match = PROPOSAL_ENTRY.fullmatch(entry)
        if match is None:
            errors.append(f"{display(PENDING)}: a proposal is one '- L<n>: ' or '- P<n>: ' line: {entry!r}")
            continue
        proposal_id, text = match.groups()
        if proposal_id in seen:
            errors.append(f"{display(PENDING)}: {proposal_id} is already in use")
        seen.add(proposal_id)
        if proposal_id.startswith("L"):
            errors.extend(f"{display(PENDING)}: {proposal_id}: {problem}" for problem in log_shape_errors(text))

    drafts = sorted(path for path in PENDING_SKILLS.iterdir()) if PENDING_SKILLS.is_dir() else []
    for draft in drafts:
        if not draft.is_dir():
            errors.append(f"{display(draft)}: pending/skills/ holds skill draft directories only")
        else:
            errors.extend(check_skill(draft, agents_text, draft=True))
    return errors, len(entries) + len(drafts)


def journal_errors() -> list[str]:
    """The journal is the loop's only evidence; reuse loop.py's own parser."""
    if not JOURNAL.is_file():
        return [f"{display(JOURNAL)}: missing; the self-improvement loop writes to it"]
    _, problems = load_module(LOOP_SCRIPT, "koteli_loop").parse_journal(read(JOURNAL))
    return [f"{display(JOURNAL)}: {problem}" for problem in problems]


def checked_parts(path: Path, line: str) -> list[str]:
    """The pieces of one line that the content tripwires read."""
    # WHY: loop.py joins a journal entry's fields with " | " and replaces any
    # pipe inside the outcome, so a pipe there is never shell syntax. Read
    # whole, "| task | Bash output ..." looks like a pipe into bash.
    if path == JOURNAL and line.startswith("- "):
        return line.split(" | ")
    return [line]


def content_errors(files: list[Path]) -> list[str]:
    errors: list[str] = []
    checks = (
        (INVISIBLE, "invisible or bidirectional Unicode character"),
        (INJECTION, "known prompt-injection phrasing"),
        (SECRET, "looks like a secret; never store credentials here"),
        (PIPE_TO_SHELL, "pipes text into an interpreter"),
    )
    for path in files:
        for number, line in enumerate(read(path).splitlines(), start=1):
            parts = checked_parts(path, line)
            for pattern, problem in checks:
                if any(pattern.search(part) for part in parts):
                    # WHY: report the location only, so a leaked secret is
                    # not copied into CI logs.
                    errors.append(f"{display(path)}:{number}: {problem}")
    return errors


def hidden_character_errors(sources: list[Path]) -> list[str]:
    """Bidi and zero-width characters in source let code read differently than it runs."""
    return [
        f"{display(path)}:{number}: invisible or bidirectional Unicode character"
        for path in sources
        for number, line in enumerate(read(path).splitlines(), start=1)
        if INVISIBLE.search(line)
    ]


def slug(heading: str) -> str:
    text = heading.strip().lower().replace("`", "")
    return re.sub(r"[^\w\- ]", "", text).replace(" ", "-")


def anchor_errors(markdown_files: list[Path]) -> list[str]:
    """A #fragment must be a heading. check_markdown_links.py checks this for every file; this copy keeps the agent files' check complete on its own."""
    errors: list[str] = []
    for source in markdown_files:
        for target, fragment in LINK_WITH_FRAGMENT.findall(FENCE.sub("", read(source))):
            path = (source.parent / target).resolve() if target else source
            # WHY: only this repository's Markdown is ours to check; a link
            # that leaves it belongs to check_markdown_links.py.
            if path.suffix != ".md" or not path.is_file() or ROOT not in path.parents:
                continue
            headings = {slug(title) for title in HEADING.findall(FENCE.sub("", read(path)))}
            if fragment.lower() not in headings:
                errors.append(f"{display(source)}: #{fragment} is not a heading in {display(path)}")
    return errors


def normalized(command: str) -> str:
    return " ".join(command.split())


def gate_parity_errors() -> list[str]:
    """The full gate is listed in three places; they must name the same steps."""
    module = load_module(GATE_SCRIPT, "koteli_gate")
    gate = {normalized(" ".join(step)) for step in module.gate_steps(False)}

    section = read(COMMANDS_MD).split("## Full gate", 1)[-1].split("\n## ", 1)[0]
    block = re.search(r"```powershell\n(.*?)```", section, re.DOTALL)
    reference = set()
    if block:
        for line in block.group(1).splitlines():
            command = line.split("#", 1)[0].strip()
            if command:
                reference.add(normalized(command))

    ci = set()
    for match in re.finditer(r"^\s*run:\s*(.+)$", read(CI_WORKFLOW), re.MULTILINE):
        command = match.group(1).replace("python3 ", "python ")
        command = command.replace(" --locked", "").replace(" --exclude koteli-gui", "")
        ci.add(normalized(command))

    errors: list[str] = []
    for name, other in ((display(COMMANDS_MD), reference), (display(CI_WORKFLOW), ci)):
        for step in sorted(gate - other):
            errors.append(f"{name}: missing gate step {step!r} from gate.py")
        for step in sorted(other - gate):
            errors.append(f"{name}: step {step!r} is not in gate.py")
    return errors


def section(text: str, heading: str) -> str | None:
    """The body of one `## heading`, or None if the file has no such section."""
    match = re.search(rf"^## {re.escape(heading)}[ \t]*\n(.*?)(?=^## |\Z)", text, re.MULTILINE | re.DOTALL)
    return match.group(1) if match else None


def table_rows(text: str) -> list[tuple[list[str], list[str]]]:
    """(header, row) cells for every row of every Markdown table in `text`."""
    rows: list[tuple[list[str], list[str]]] = []
    header: list[str] | None = None
    for line in text.splitlines():
        if not line.startswith("|"):
            header = None
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if header is None:
            header = cells
        elif not all(set(cell) <= set("-: ") for cell in cells):
            rows.append((header, cells))
    return rows


def task_index(text: str) -> tuple[dict[str, tuple[str, str]], list[str]]:
    """Each task ID's `## ` section and status, and tasks without a status."""
    tasks: dict[str, tuple[str, str]] = {}
    errors: list[str] = []
    headings = list(TASK_HEADING.finditer(text))
    for number, match in enumerate(headings):
        end = headings[number + 1].start() if number + 1 < len(headings) else len(text)
        sections = re.findall(r"^## (.+?)\s*$", text[: match.start()], re.MULTILINE)
        status = TASK_STATUS.search(text[match.end() : end])
        if status is None:
            errors.append(f"{display(TASKS_MD)}: {match.group(1)} has no **Status** with a fixed value")
            continue
        tasks[match.group(1)] = (sections[-1] if sections else "", status.group(1))
    return tasks, errors


def tracker_errors() -> list[str]:
    """Structural invariants of the development flow; choosing work stays with people and agents."""
    missing = [path for path in (NOW_MD, TASKS_MD, GAPS_MD, FLOW_DOC, SELECT_WORK) if not path.is_file()]
    if missing:
        return [f"{display(path)}: missing; the development flow needs it" for path in missing]

    tasks, errors = task_index(read(TASKS_MD))
    for task_id, (where, status) in tasks.items():
        if where == "Active" and status in CLOSED_STATES:
            errors.append(f"{display(TASKS_MD)}: {task_id} is {status} but listed under Active; move it to its history")

    for header, row in table_rows(read(GAPS_MD)):
        if "Status" in header and len(row) > header.index("Status"):
            status = row[header.index("Status")]
            if status not in GAP_CLASSES:
                errors.append(f"{display(GAPS_MD)}: {row[0]}: status {status!r} is not one of {sorted(GAP_CLASSES)}")

    now = read(NOW_MD)
    initiative = section(now, "Initiative")
    queue = [row for _, row in table_rows(section(now, "Queue") or "")]
    if initiative is None:
        return errors + [f"{display(NOW_MD)}: needs an '## Initiative' section, 'None' when nothing is active"]
    if initiative.strip() == "None":
        if queue:
            errors.append(f"{display(NOW_MD)}: no Initiative is active, so remove its stale queue")
        return errors
    ids = INITIATIVE_ID.findall(initiative)
    if len(ids) != 1:
        errors.append(f"{display(NOW_MD)}: name exactly one active Initiative with '**ID**: I-<n>', found {len(ids)}")
    if INITIATIVE_STATUS.search(initiative) is None:
        errors.append(f"{display(NOW_MD)}: the Initiative needs '**Status**: proposed' or 'approved'")
    if not queue:
        errors.append(f"{display(NOW_MD)}: an active Initiative needs a '## Queue' table of slices")
    for row in queue:
        if len(row) < 4:
            errors.append(f"{display(NOW_MD)}: queue row needs Slice, acceptance, Task, and State: {row[0]!r}")
            continue
        slice_id, task, state = row[0], row[2], row[3]
        if state not in TASK_STATES:
            errors.append(f"{display(NOW_MD)}: {slice_id}: state {state!r} is not one of {sorted(TASK_STATES)}")
        if task == "to create":
            if state != "pending":
                errors.append(f"{display(NOW_MD)}: {slice_id} is {state}; create its task in {display(TASKS_MD)}")
        elif not TASK_ID.fullmatch(task) or task not in tasks:
            errors.append(f"{display(NOW_MD)}: {slice_id}: task {task!r} is not in {display(TASKS_MD)}")
        elif state not in CLOSED_STATES and tasks[task][0] != "Active":
            errors.append(f"{display(NOW_MD)}: {slice_id} is {state}, so {task} belongs under Active")
    return errors


def main() -> int:
    for stream in (sys.stdout, sys.stderr):
        # WHY: Windows consoles may not encode every character in a lesson.
        stream.reconfigure(errors="backslashreplace")  # type: ignore[attr-defined]
    agents_text = read(AGENTS_MD)
    files = [AGENTS_MD] + sorted(
        path
        for path in AGENTS_DIR.rglob("*")
        if path.is_file() and path.suffix in TEXT_SUFFIXES and "__pycache__" not in path.parts
    )
    # WHY: the agent tooling itself must read the way it runs. Other scripts
    # are out of scope: the TUI seeder holds bidi text on purpose, as fixtures.
    sources = [Path(__file__).resolve()] + sorted(
        path for path in (SCRIPTS_DIR / "tests").rglob("*.py") if "__pycache__" not in path.parts
    )
    markdown = [path for path in files if path.suffix == ".md"]

    skill_problems, skill_count = skill_errors(agents_text)
    rule_problems, rule_count = rule_errors(agents_text)
    learned_problems, lessons = learned_errors(agents_text)
    pending_problems, pending_count = pending_errors(agents_text, lessons)
    errors = [
        *skill_problems,
        *rule_problems,
        *learned_problems,
        *pending_problems,
        *journal_errors(),
        *content_errors(files),
        *hidden_character_errors(sources),
        *anchor_errors(markdown),
        *gate_parity_errors(),
        *tracker_errors(),
    ]

    if errors:
        print("\n".join(errors), file=sys.stderr)
        print(f"{len(errors)} problem(s) in agent instruction files", file=sys.stderr)
        return 1

    print(
        f"checked {skill_count} skills, {rule_count} rules, {len(lessons)} learned lessons, "
        f"{pending_count} pending proposals, and {len(files) + len(sources)} files"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
