"""Bookkeeping for the self-improvement loop: journal, proposals, usage, nudges.

Agents propose; the user approves. Nothing an agent proposes is loaded as an
instruction until `approve` moves it into place.

    loop.py log "<outcome>" [--kind task|curate] [--used NAMES] [--helped NAMES]
                [--misled NAMES] [--changed NAMES]
    loop.py propose lesson "<lesson>"    queue a lesson for AGENTS.md
    loop.py propose change "<change>"    queue an edit to a lesson, rule, or skill
    loop.py pending                      list what waits for approval
    loop.py approve ID                   apply a lesson or skill draft; clear an applied change
                                         and restart the counts of the items it names
    loop.py reject ID                    drop a proposal
    loop.py status                       usage of every lesson, skill, and rule
    loop.py nudge                        the reminder gate.py prints after a passing gate

NAMES is a comma-separated list of skill names, rules/<name>, or lesson IDs
such as L3; "-" means none. An item's counts restart after an entry lists it
under --changed. Skill drafts live in .agents/pending/skills/<name>/. Each new
journal entry is a file of its own under .agents/journal/; journal.md holds the
entries from before that.
"""

from __future__ import annotations

import argparse
import datetime as dt
import re
import shutil
import subprocess
import sys
import unicodedata
from dataclasses import dataclass
from pathlib import Path


ROOT = Path(__file__).resolve().parents[4]
AGENTS_MD = ROOT / "AGENTS.md"
AGENTS_DIR = ROOT / ".agents"
# WHY a file for each new entry: GitHub ignores the union merge driver, so two
# open pull requests that each added a line at the end of one file conflicted as
# soon as one of them merged. Files of their own never do.
JOURNAL = AGENTS_DIR / "journal.md"
JOURNAL_DIR = AGENTS_DIR / "journal"
PENDING = AGENTS_DIR / "pending.md"
PENDING_SKILLS = AGENTS_DIR / "pending" / "skills"
SKILLS = AGENTS_DIR / "skills"
LEARNED_START = "<!-- learned:start -->"
LEARNED_END = "<!-- learned:end -->"
PENDING_START = "<!-- pending:start -->"
PENDING_END = "<!-- pending:end -->"
LOOP = "python .agents/skills/improve-agents/scripts/loop.py"

# WHY: Hermes's curator runs every 7 days; ten tasks bound the gap in busy weeks.
CURATE_AFTER_DAYS = 7
CURATE_AFTER_TASKS = 10
# WHY: helping twice is this repo's bar for a rule: add one only after a repeat.
PROMOTE_AFTER_HELPED = 2
# WHY: Hermes marks skills stale after 30 unused days; also requiring 20 unused
# tasks keeps a quiet month from retiring everything.
STALE_AFTER_DAYS = 30
STALE_AFTER_TASKS = 20
# WHY: mirrors check_agent_files.py, so approving never overfills Learned.
MAX_LEARNED_ENTRIES = 5
MAX_LEARNED_CHARS = 900

ENTRY = re.compile(
    r"- (?P<date>\d{4}-\d{2}-\d{2}) \| (?P<kind>task|curate|review) \| (?P<outcome>[^|]+?)"
    r" \| used: (?P<used>[^|]*?) \| helped: (?P<helped>[^|]*?)"
    r" \| misled: (?P<misled>[^|]*?) \| changed: (?P<changed>[^|]*?)"
)
# The UTC time an entry was written, to the microsecond: names sort by time.
ENTRY_FILE = re.compile(r"\d{8}T\d{12}Z\.md")
LESSON_LINE = re.compile(r"- (L\d+): \S")
PROPOSAL_LINE = re.compile(r"- ([LP]\d+): (\S.*)")
ID_MENTION = re.compile(r"\b([LP])(\d+)\b")
SAFE_NAME = re.compile(r"[\w./-]+")
SKILL_NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
ORIGIN_AGENT = re.compile(r"^\s+origin:\s*agent\s*$", re.MULTILINE)


@dataclass(frozen=True)
class Entry:
    date: dt.date
    kind: str
    outcome: str
    used: frozenset[str]
    helped: frozenset[str]
    misled: frozenset[str]
    changed: frozenset[str]

    @property
    def touched(self) -> frozenset[str]:
        """Everything a task used, including what it marked helped or misled."""
        return self.used | self.helped | self.misled


@dataclass(frozen=True)
class Item:
    name: str
    kind: str  # lesson, skill, or rule
    pinned: bool  # never retired by stats: rules and skills written by people


@dataclass(frozen=True)
class Stats:
    uses: int
    helped: int
    misled: int
    last_used: dt.date | None
    idle_days: int | None  # since last use or change; None when unknown
    idle_tasks: int


class LoopError(Exception):
    """A request loop.py refuses; the message tells the agent what to do instead."""


def local_today() -> dt.date:
    # WHY: journal dates follow the user's calendar, so take the local zone explicitly.
    return dt.datetime.now().astimezone().date()


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8").replace("\r\n", "\n")


def write(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8", newline="\n")


def one_line(value: str) -> str:
    """Collapse whitespace and refuse control or invisible format characters."""
    text = " ".join(value.split())
    # WHY: a newline would forge a second journal or proposal line, and
    # format characters (bidi overrides, zero-width) hide what a line says.
    if any(unicodedata.category(char) in {"Cc", "Cf"} for char in text):
        raise LoopError("text must not contain control or invisible format characters")
    if not text:
        raise LoopError("text must not be empty")
    return text


def split_names(value: str) -> frozenset[str]:
    value = value.strip()
    if value in {"", "-"}:
        return frozenset()
    return frozenset(part.strip() for part in value.split(",") if part.strip())


def joined(names: frozenset[str]) -> str:
    return ", ".join(sorted(names)) if names else "-"


def span(text: str, start: str, end: str) -> tuple[int, int] | None:
    """Character range between two markers, or None if they are missing or swapped."""
    first = text.find(start)
    last = text.find(end)
    if first < 0 or last < first:
        return None
    return first + len(start), last


def lines_between(text: str, start: str, end: str) -> list[str]:
    bounds = span(text, start, end)
    if bounds is None:
        return []
    return [line.strip() for line in text[bounds[0] : bounds[1]].splitlines() if line.strip()]


def parse_journal(text: str) -> tuple[list[Entry], list[str]]:
    """Return the journal entries and one problem per malformed entry line."""
    entries: list[Entry] = []
    problems: list[str] = []
    for number, line in enumerate(text.splitlines(), start=1):
        if not line.startswith("- "):
            continue
        match = ENTRY.fullmatch(line.rstrip())
        if match is None:
            problems.append(f"line {number}: not a journal entry: {line!r}")
            continue
        try:
            date = dt.date.fromisoformat(match["date"])
        except ValueError:
            problems.append(f"line {number}: invalid date {match['date']!r}")
            continue
        entries.append(
            Entry(
                date=date,
                kind=match["kind"],
                outcome=match["outcome"].strip(),
                used=split_names(match["used"]),
                helped=split_names(match["helped"]),
                misled=split_names(match["misled"]),
                changed=split_names(match["changed"]),
            )
        )
    return entries, problems


def entry_files() -> list[Path]:
    """The entries written as files of their own, oldest first."""
    return sorted(JOURNAL_DIR.glob("*")) if JOURNAL_DIR.is_dir() else []


def entry_file_problem(path: Path, entries: list[Entry]) -> str | None:
    """What keeps a file from being one whole entry that sorts by its time."""
    # WHY: an entry in a misnamed file would count at the wrong time, and text
    # beside an entry would be read by nobody.
    if ENTRY_FILE.fullmatch(path.name) is None:
        return "not named by its time; let loop.py log write it"
    if len(entries) != 1:
        return f"holds {len(entries)} entries, not one"
    if len(read(path).splitlines()) != 1:
        return "holds more than its entry"
    return None


def load_journal() -> tuple[list[Entry], list[str]]:
    """Every entry, the history in journal.md first, and each problem with its file."""
    if not JOURNAL.is_file():
        return [], [f"{JOURNAL.relative_to(ROOT).as_posix()}: missing; the self-improvement loop reads its history there"]
    entries, malformed = parse_journal(read(JOURNAL))
    problems = [f"{JOURNAL.relative_to(ROOT).as_posix()}: {problem}" for problem in malformed]
    for path in entry_files():
        found, malformed = parse_journal(read(path))
        problem = None if malformed else entry_file_problem(path, found)
        problems += [f"{path.relative_to(ROOT).as_posix()}: {text}" for text in (*malformed, problem) if text]
        entries += found
    return entries, problems


def learned_ids(agents_text: str) -> list[str]:
    return [
        match.group(1)
        for line in lines_between(agents_text, LEARNED_START, LEARNED_END)
        if (match := LESSON_LINE.match(line))
    ]


def pending_proposals() -> dict[str, str]:
    """Queued lessons and changes, by ID."""
    if not PENDING.is_file():
        return {}
    return {
        match.group(1): match.group(2)
        for line in lines_between(read(PENDING), PENDING_START, PENDING_END)
        if (match := PROPOSAL_LINE.fullmatch(line))
    }


def pending_drafts() -> list[str]:
    if not PENDING_SKILLS.is_dir():
        return []
    return sorted(path.parent.name for path in PENDING_SKILLS.glob("*/SKILL.md"))


def known_items() -> dict[str, Item]:
    """Every live name the journal may reference, with its kind."""
    items: dict[str, Item] = {}
    for lesson in learned_ids(read(AGENTS_MD)):
        items[lesson] = Item(lesson, "lesson", pinned=False)
    for skill in sorted(SKILLS.glob("*/SKILL.md")):
        frontmatter = read(skill).split("\n---\n", 1)[0]
        pinned = ORIGIN_AGENT.search(frontmatter) is None
        items[skill.parent.name] = Item(skill.parent.name, "skill", pinned)
    for rule in sorted((AGENTS_DIR / "rules").glob("*.md")):
        name = f"rules/{rule.stem}"
        items[name] = Item(name, "rule", pinned=True)
    return items


def items_named_in(text: str) -> frozenset[str]:
    """The lessons, skills, and rules a change proposal names, as the journal spells them."""
    # WHY: an applied change resets what its target has to prove. Listing the
    # target under `changed` restarts its counts, so marks from before the fix
    # stop asking for another revision.
    return frozenset(
        item.name
        for item in known_items().values()
        # A whole name only: "rules/rust" inside ".agents/rules/rust.md", not inside "rules/rusty".
        if re.search(rf"(?<![\w-]){re.escape(item.name)}(?![\w-])", text)
    )


def next_id(prefix: str) -> str:
    """One past every ID ever used, so a retired ID is never reused.

    Only entries count — lessons, queued proposals, and journal lines — so an
    example ID in a file's prose never shifts the numbering.
    """
    lines = lines_between(read(AGENTS_MD), LEARNED_START, LEARNED_END)
    if PENDING.is_file():
        lines += lines_between(read(PENDING), PENDING_START, PENDING_END)
    for path in (JOURNAL, *entry_files()):
        if path.is_file():
            lines += [line for line in read(path).splitlines() if line.startswith("- ")]
    numbers = [int(number) for line in lines for kind, number in ID_MENTION.findall(line) if kind == prefix]
    return f"{prefix}{max(numbers, default=0) + 1}"


def introduced(item: Item) -> dt.date | None:
    """When git first recorded the item; None while it is uncommitted."""
    if item.kind == "lesson":
        command = ["git", "log", "--reverse", "--format=%cs", f"-S- {item.name}: ", "--", "AGENTS.md"]
    elif item.kind == "skill":
        path = f".agents/skills/{item.name}/SKILL.md"
        command = ["git", "log", "--reverse", "--format=%cs", "--diff-filter=A", "--", path]
    else:
        return None
    try:
        result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, check=False)
    except FileNotFoundError:
        return None
    dates = result.stdout.split()
    if result.returncode != 0 or not dates:
        return None
    return dt.date.fromisoformat(dates[0])


def stats_for(item: Item, entries: list[Entry], today: dt.date, since: dt.date | None) -> Stats:
    """Count uses after the item's last change; `since` dates items the journal never saw."""
    last_change = max((i for i, entry in enumerate(entries) if item.name in entry.changed), default=-1)
    counted = [entry for entry in entries[last_change + 1 :] if entry.kind == "task"]
    last_use = max(
        (i for i, entry in enumerate(entries) if entry.kind == "task" and item.name in entry.touched),
        default=-1,
    )
    anchor = max(last_change, last_use)
    if anchor >= 0:
        anchor_date: dt.date | None = entries[anchor].date
        idle_tasks = sum(1 for entry in entries[anchor + 1 :] if entry.kind == "task")
    else:
        anchor_date = since
        idle_tasks = sum(
            1 for entry in entries if entry.kind == "task" and (since is None or entry.date >= since)
        )
    return Stats(
        uses=sum(item.name in entry.touched for entry in counted),
        helped=sum(item.name in entry.helped for entry in counted),
        misled=sum(item.name in entry.misled for entry in counted),
        last_used=entries[last_use].date if last_use >= 0 else None,
        idle_days=(today - anchor_date).days if anchor_date else None,
        idle_tasks=idle_tasks,
    )


def suggestion(item: Item, stats: Stats) -> str:
    if stats.misled:
        return f"propose a revision or removal: misled {stats.misled}x since its last change"
    if item.kind == "lesson" and stats.helped >= PROMOTE_AFTER_HELPED:
        return f"propose promotion into its rule: helped {stats.helped}x"
    if (
        not item.pinned
        and stats.idle_days is not None
        and stats.idle_days >= STALE_AFTER_DAYS
        and stats.idle_tasks >= STALE_AFTER_TASKS
    ):
        return f"propose retirement: unused for {stats.idle_days} days and {stats.idle_tasks} tasks"
    return ""


def curation_state(entries: list[Entry], today: dt.date) -> tuple[bool, str]:
    last = max((i for i, entry in enumerate(entries) if entry.kind == "curate"), default=-1)
    if last < 0:
        return True, "no curation recorded yet"
    tasks = sum(1 for entry in entries[last + 1 :] if entry.kind == "task")
    days = (today - entries[last].date).days
    due = tasks >= CURATE_AFTER_TASKS or (days >= CURATE_AFTER_DAYS and tasks > 0)
    return due, f"{days} days and {tasks} tasks since the last curation"


def append_journal(
    kind: str,
    outcome: str,
    used: frozenset[str] = frozenset(),
    helped: frozenset[str] = frozenset(),
    misled: frozenset[str] = frozenset(),
    changed: frozenset[str] = frozenset(),
) -> str:
    if not JOURNAL.is_file():
        raise LoopError(f"{JOURNAL.relative_to(ROOT).as_posix()} is missing")
    line = (
        f"- {local_today().isoformat()} | {kind} | {outcome.replace('|', '/')} | used: {joined(used)}"
        f" | helped: {joined(helped)} | misled: {joined(misled)} | changed: {joined(changed)}"
    )
    if ENTRY.fullmatch(line) is None:
        raise LoopError(f"cannot write a valid journal entry from {line!r}")
    JOURNAL_DIR.mkdir(exist_ok=True)
    path = JOURNAL_DIR / f"{dt.datetime.now(dt.timezone.utc):%Y%m%dT%H%M%S%f}Z.md"
    # WHY "x": an entry is evidence, so a second one in the same microsecond
    # fails loudly instead of replacing the first.
    with path.open("x", encoding="utf-8", newline="\n") as file:
        file.write(line + "\n")
    return line


def remove_proposal(proposal_id: str) -> str:
    """Delete one queued proposal and return its text."""
    text = read(PENDING)
    bounds = span(text, PENDING_START, PENDING_END)
    if bounds is None:
        raise LoopError(f"{PENDING.relative_to(ROOT).as_posix()} lost its pending markers")
    before, block, after = text[: bounds[0]], text[bounds[0] : bounds[1]], text[bounds[1] :]
    kept: list[str] = []
    removed = None
    for line in block.splitlines(keepends=True):
        match = PROPOSAL_LINE.fullmatch(line.strip())
        if match and match.group(1) == proposal_id:
            removed = match.group(2)
            continue
        kept.append(line)
    if removed is None:
        raise LoopError(f"{proposal_id} is not pending; see `{LOOP} pending`")
    write(PENDING, before + "".join(kept) + after)
    return removed


def draft_path(name: str) -> Path:
    # WHY: the name becomes a path that approve moves and reject deletes, so it
    # must be a plain skill name, never "..", a separator, or an absolute path.
    if not SKILL_NAME.fullmatch(name):
        raise LoopError(f"{name!r} is not a lesson ID, a change ID, or a skill name")
    draft = PENDING_SKILLS / name
    if not (draft / "SKILL.md").is_file():
        raise LoopError(f"no skill draft at {draft.relative_to(ROOT).as_posix()}/SKILL.md")
    return draft


def command_log(args: argparse.Namespace) -> int:
    known = known_items()
    used, helped, misled = (split_names(value) for value in (args.used, args.helped, args.misled))
    unknown = sorted((used | helped | misled) - set(known))
    if unknown:
        raise LoopError(f"unknown names {', '.join(unknown)}; known: {', '.join(sorted(known))}")
    changed = split_names(args.changed)
    unsafe = sorted(name for name in changed if not SAFE_NAME.fullmatch(name))
    if unsafe:
        raise LoopError(f"--changed takes names or paths, not text: {unsafe!r}")
    line = append_journal(args.kind, one_line(args.outcome), used, helped, misled, changed)
    print(f"loop: logged {line}")
    return 0


def command_propose(args: argparse.Namespace) -> int:
    if not PENDING.is_file() or span(read(PENDING), PENDING_START, PENDING_END) is None:
        raise LoopError(f"{PENDING.relative_to(ROOT).as_posix()} is missing its pending markers")
    proposal_id = next_id("L" if args.kind == "lesson" else "P")
    line = f"- {proposal_id}: {one_line(args.text)}"
    text = read(PENDING)
    end = text.find(PENDING_END)
    write(PENDING, text[:end] + line + "\n" + text[end:])
    print(f"loop: proposed {line}")
    print(f"loop: it stays inactive until the user runs: {LOOP} approve {proposal_id}")
    return 0


def command_pending(_: argparse.Namespace) -> int:
    proposals = pending_proposals()
    drafts = pending_drafts()
    if not proposals and not drafts:
        print("loop: nothing is waiting for approval")
        return 0
    for proposal_id, text in proposals.items():
        print(f"  {proposal_id:<6} {text}")
    for name in drafts:
        print(f"  {name:<6} skill draft in .agents/pending/skills/{name}/")
    print(f"loop: approve with `{LOOP} approve <id>`, or drop with `{LOOP} reject <id>`")
    return 0


def command_approve(args: argparse.Namespace) -> int:
    target = args.id
    changed = frozenset({target})
    if re.fullmatch(r"L\d+", target):
        agents = read(AGENTS_MD)
        if len(learned_ids(agents)) >= MAX_LEARNED_ENTRIES:
            raise LoopError(
                f"Learned already holds {MAX_LEARNED_ENTRIES} lessons; curate before approving another, "
                "or propose it as a change to the rule, skill, or reference that owns its scope"
            )
        bounds = span(agents, LEARNED_START, LEARNED_END)
        if bounds is None:
            raise LoopError("AGENTS.md lost its learned markers")
        # WHY: approving a long lesson must not leave AGENTS.md over the cap
        # that check_agent_files.py enforces on the next gate run.
        lesson = pending_proposals().get(target)
        if lesson is not None:
            entries = lines_between(agents, LEARNED_START, LEARNED_END)
            characters = sum(len(entry) for entry in entries) + len(f"- {target}: {lesson}")
            if characters > MAX_LEARNED_CHARS:
                raise LoopError(
                    f"Learned would use {characters} characters with {target} (max {MAX_LEARNED_CHARS}); "
                    "shorten it or propose it as a change to the rule, skill, or reference that owns its scope"
                )
        lesson = remove_proposal(target)
        write(AGENTS_MD, agents[: bounds[1]] + f"- {target}: {lesson}\n" + agents[bounds[1] :])
        outcome = f"approve lesson {target}"
    elif re.fullmatch(r"P\d+", target):
        changed |= items_named_in(remove_proposal(target))
        outcome = f"approve change {target}, applied by hand"
    else:
        draft = draft_path(target)
        destination = SKILLS / target
        if destination.exists():
            raise LoopError(f"{destination.relative_to(ROOT).as_posix()} already exists")
        shutil.move(str(draft), str(destination))
        outcome = f"approve skill {target}"
        print(f"loop: add a row for {target} to the routing table in AGENTS.md")
    print(f"loop: logged {append_journal('review', outcome, changed=changed)}")
    print("loop: run python scripts/check_agent_files.py")
    return 0


def command_reject(args: argparse.Namespace) -> int:
    target = args.id
    if re.fullmatch(r"[LP]\d+", target):
        remove_proposal(target)
    else:
        shutil.rmtree(draft_path(target))
    print(f"loop: logged {append_journal('review', f'reject {target}', changed=frozenset({target}))}")
    return 0


def command_status(_: argparse.Namespace) -> int:
    entries, problems = load_journal()
    today = local_today()
    due, detail = curation_state(entries, today)
    tasks = sum(1 for entry in entries if entry.kind == "task")
    waiting = len(pending_proposals()) + len(pending_drafts())
    print(
        f"loop: {tasks} tasks journaled; {detail}" + ("; curation due" if due else "")
        + f"; proposals waiting for approval: {waiting}"
    )
    items = known_items()
    for kind, title in (("lesson", "lessons"), ("skill", "skills"), ("rule", "rules")):
        group = [item for item in items.values() if item.kind == kind]
        print(f"\n{title}")
        if not group:
            print("  (none)")
        for item in group:
            stats = stats_for(item, entries, today, None if item.pinned else introduced(item))
            last = stats.last_used.isoformat() if stats.last_used else "never"
            tag = "pinned" if item.pinned else "agent" if kind == "skill" else ""
            hint = suggestion(item, stats)
            print(
                f"  {item.name:<26} {tag:<6} uses {stats.uses:<3} helped {stats.helped:<3}"
                f" misled {stats.misled:<3} last {last}" + (f"  -> {hint}" if hint else "")
            )
    for problem in problems:
        print(f"loop: {problem}", file=sys.stderr)
    return 1 if problems else 0


def command_nudge(_: argparse.Namespace) -> int:
    entries, problems = load_journal()
    today = local_today()
    print(f'loop: journal this task: {LOOP} log "<outcome>" --used <names>')
    due, detail = curation_state(entries, today)
    if due:
        print(f"loop: curation due ({detail}): run improve-agents and follow references/curation.md")
    for item in known_items().values():
        stats = stats_for(item, entries, today, None)
        if stats.misled:
            print(f"loop: {item.name} misled {stats.misled}x since its last change: propose a revision")
    waiting = len(pending_proposals()) + len(pending_drafts())
    if waiting:
        print(f"loop: proposals waiting for the user's approval: {waiting} ({LOOP} pending)")
    for problem in problems:
        print(f"loop: {problem}", file=sys.stderr)
    return 1 if problems else 0


def main() -> int:
    for stream in (sys.stdout, sys.stderr):
        # WHY: Windows consoles may not encode every character in a journal line.
        stream.reconfigure(errors="backslashreplace")  # type: ignore[attr-defined]
    parser = argparse.ArgumentParser(description="Bookkeeping for the self-improvement loop.")
    commands = parser.add_subparsers(dest="command")
    log = commands.add_parser("log", help="write one journal entry")
    log.add_argument("outcome", help="what the task achieved, like a commit subject")
    log.add_argument("--kind", choices=("task", "curate"), default="task")
    for name in ("used", "helped", "misled", "changed"):
        log.add_argument(f"--{name}", default="-", help="comma-separated names, or -")
    propose = commands.add_parser("propose", help="queue a lesson or change for approval")
    propose.add_argument("kind", choices=("lesson", "change"))
    propose.add_argument("text", help="one line: the lesson, or the file and the exact change")
    commands.add_parser("pending", help="list what waits for approval")
    for name, text in (("approve", "apply a proposal the user approved"), ("reject", "drop a proposal")):
        command = commands.add_parser(name, help=text)
        command.add_argument("id", help="a lesson ID (L4), a change ID (P2), or a skill draft name")
    commands.add_parser("status", help="usage per lesson, skill, and rule, with suggestions")
    commands.add_parser("nudge", help="the reminder gate.py prints after a passing gate")
    args = parser.parse_args()
    handlers = {
        "log": command_log,
        "propose": command_propose,
        "pending": command_pending,
        "approve": command_approve,
        "reject": command_reject,
        "nudge": command_nudge,
    }
    try:
        return handlers.get(args.command, command_status)(args)
    except LoopError as error:
        print(f"loop: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
