"""Fail when workspace package dependencies violate the documented layering."""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]

# These are the only direct workspace dependencies allowed for reusable crates.
# General-purpose crates from crates.io are intentionally outside this map.
ALLOWED_INTERNAL_DEPENDENCIES: dict[str, set[str]] = {
    "koteli-shared": set(),
    "koteli-core": {"koteli-shared"},
    "koteli-protocol": {"koteli-shared"},
    "koteli-client": {"koteli-shared", "koteli-protocol"},
    "koteli-semantic": set(),
    # WHY: the agent graph is the daemon's state (it folds the event bus and
    # serves snapshots) that the TUI and the GUI mirror; it reads task
    # summaries and events and nothing else.
    "koteli-graph": {"koteli-shared", "koteli-protocol"},
    "koteli-infrastructure": {"koteli-shared", "koteli-core"},
    "koteli-agents": {"koteli-shared", "koteli-core"},
    "koteli-application": {
        "koteli-shared",
        "koteli-core",
        "koteli-protocol",
        "koteli-client",
        "koteli-graph",
        "koteli-infrastructure",
        "koteli-agents",
        "koteli-semantic",
    },
    # Executables are composition roots, but "composition root" is not a blank
    # cheque: each one still declares the layers it is allowed to compose.
    # WHY: the pre-Phase-13 map covered crates/ only, so every app-level
    # boundary drift (TUI adapters, daemon->client) was invisible to CI.
    "kotelid": {"koteli-shared", "koteli-protocol", "koteli-application"},
    # WHY: `koteli-core` sits below apps in the enforced direction, so a client
    # depending on it is downward, not an inversion. The TUI already uses the
    # pattern SYSTEM_OWNED_PORTS blesses below -- an RPC-backed ChatBackend
    # (`DaemonChatBackend` reaches the provider only via `chat_completion`) with
    # client-local tools over the user's own workspace. `koteli-cli` has carried
    # this edge since the app-level map was written; omitting it for `koteli`
    # described the same architecture as debt in one app and policy in the other.
    "koteli": {
        "koteli-shared",
        "koteli-core",
        "koteli-protocol",
        "koteli-client",
        "koteli-graph",
        "koteli-application",
    },
    "koteli-gui": {"koteli-shared", "koteli-protocol", "koteli-client", "koteli-graph"},
    "koteli-cli": {
        "koteli-shared",
        "koteli-protocol",
        "koteli-core",
        "koteli-client",
        "koteli-infrastructure",
        "koteli-application",
    },
}

# Production dependency edges that violate the map above and are not yet
# repaired. Each entry is a ratchet, not an excuse: an edge listed here does
# not fail the build, but an entry that no longer matches a real edge DOES
# fail, so the list can only shrink. Remove the entry in the phase that
# removes the dependency.
KNOWN_BOUNDARY_DEBT: dict[tuple[str, str], str] = {}

# Core ports that describe system-owned resources. An executable implementing
# one is not composing the system, it is re-implementing it -- which is how a
# second FilesystemRepository reached production with every boundary check
# passing. ChatBackend and Tool are deliberately absent: an RPC-backed
# ChatBackend and client-local Tools are the correct client-side pattern.
SYSTEM_OWNED_PORTS = (
    "Repository",
    "SamplingBackend",
    "ValidationPipeline",
    "WorkflowDriver",
    "BehaviorFactory",
    "EventJournal",
)
PORT_IMPL = re.compile(
    r"^impl(?:<[^>]*>)?\s+(?:" + "|".join(SYSTEM_OWNED_PORTS) + r")\s+for\s+",
    re.MULTILINE,
)
# Known port re-implementations inside apps/, keyed by path. Same ratchet rule
# as KNOWN_BOUNDARY_DEBT: a stale entry fails the check.
KNOWN_PORT_IMPL_DEBT: dict[str, str] = {}

# Metadata cannot identify which module supplied a symbol. These narrow source
# checks protect the Phase 3 composition boundaries that matter at symbol level.
FORBIDDEN_SOURCE_IMPORTS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("crates/agents/src", ("koteli_infrastructure",)),
    ("crates/infrastructure/src", ("koteli_client", "koteli_protocol")),
    ("apps/kotelid/src", ("koteli_client::transport",)),
    ("apps/kotelid/src", ("koteli_core", "koteli_infrastructure")),
    ("apps/tui/src/model", ("koteli_infrastructure",)),
    ("apps/tui/src/view", ("koteli_infrastructure",)),
)

RPC_METHOD_SPELLINGS = (
    "submit_task",
    "list_tasks",
    "get_task",
    "cancel_task",
    "retry_task",
    "list_agents",
    "kill_agent",
    "get_agent_profiles",
    "chat_completion",
    "chat_completion_stream",
    "daemon_status",
    "subscribe",
    "unsubscribe",
)
RAW_RPC_METHOD = re.compile(
    r'["\'](?:' + "|".join(map(re.escape, RPC_METHOD_SPELLINGS)) + r')["\']'
)
# Literals that share an RPC spelling but are not request methods, keyed by
# (path, literal). Keep entries exact so a real method string still fails.
RAW_RPC_METHOD_EXEMPTIONS = {
    # HTML class/id word marking newsletter chrome in readable-page extraction.
    ("crates/infrastructure/src/tools/web/readable.rs", '"subscribe"'),
}
SEMANTIC_IMPURE_API = re.compile(r"\b(?:std::fs|std::net|std::process|tokio)\b")
# The graph model also stays free of any client's toolkit, so each client
# renders it its own way.
GRAPH_IMPURE_API = re.compile(
    r"\b(?:std::fs|std::net|std::process|std::env|tokio|gpui|ratatui|crossterm)\b"
)
HUMAN_TASK_CREATION = re.compile(
    r"\b(?:submit_task|create_test_task|build_task|TaskRequest)\b"
)
PRODUCTION_MOCK_TYPE = re.compile(
    r"\b(?:struct|enum|union|trait|type)\s+(Mock[A-Za-z0-9_]*)\b"
)
REMOVED_INFRASTRUCTURE_PATHS = (
    "koteli_infrastructure::capability",
    "koteli_infrastructure::chat",
    "koteli_infrastructure::chat_tools",
    "koteli_infrastructure::fs_repo",
    "koteli_infrastructure::llm",
    "koteli_infrastructure::sandbox",
)
REMOVED_AGENT_SYMBOL = re.compile(
    r"\b(?:AppBehaviorFactory|WorkerAgent|new_with_prepared_repository)\b"
    r"|\.set_runtime\s*\("
)
AGENT_PROVIDER_LOOKUP = re.compile(
    r"\b(?:std::env::var|env::var|provider_env_var_names|resolve_api_key|create_backend)\b"
    r"|(?:API_KEY|api_key)"
)
REMOVED_CLIENT_SYMBOL = re.compile(
    r"\b(?:send_frame_tcp|send_frame_raw|recv_frame_stream|UnexpectedResponse)\b"
)
PORT_ONLY_DAEMON_CONNECTION = re.compile(
    r'DaemonClient::connect_to\s*\(\s*"127\.0\.0\.1"'
    r"|\bchat_daemon_port\b"
)
CLI_RUNTIME_ASSEMBLY = re.compile(
    r"\b(?:Runtime|EventBus|Scheduler)::new\s*\("
    r"|\b(?:ApplicationBehaviorFactory|FilesystemRepository|InMemoryRepository"
    r"|CommandValidationPipeline|TransactionalWorkflowDriver)\b"
    r"|\bprovider::(?:create_backend|resolve_api_key)\s*\("
)
COMMAND_LEVEL_PROCESS_EXIT = re.compile(r"\b(?:std::)?process::exit\s*\(")
REQUIRED_CLI_BOOTSTRAP_SYMBOLS = (
    "load_daemon_config",
    "bootstrap_daemon_runtime",
)
REMOVED_TUI_PROTOTYPE_PATHS = (
    "apps/tui/src/compaction/algorithms.rs",
    "apps/tui/src/compaction/auto_tune.rs",
    "apps/tui/src/compaction/ccr.rs",
    "apps/tui/src/compaction/conservative.rs",
    "apps/tui/src/compaction/crusher.rs",
    "apps/tui/src/compaction/dedup.rs",
    "apps/tui/src/compaction/offload.rs",
    "apps/tui/src/compaction/precall.rs",
    "apps/tui/src/compaction/progressive.rs",
    "apps/tui/src/compaction/reformat.rs",
    "apps/tui/src/compaction/router.rs",
    "apps/tui/src/compaction/safety.rs",
    "apps/tui/src/compaction/skeleton.rs",
    "apps/tui/src/session/learnings.rs",
    "apps/tui/src/view/theme.rs",
)
TUI_FILESYSTEM_IO = re.compile(
    r"\b(?:std|tokio)::fs\b"
    r"|\bfs::(?:canonicalize|copy|create_dir|metadata|read|remove|rename|write)"
    r"|\b(?:File|OpenOptions)::open\s*\("
)
UNBOUNDED_CHANNEL = re.compile(
    r"\b(?:UnboundedSender|UnboundedReceiver|unbounded_channel)\b"
)
CHAT_CHANNEL_MARKER = re.compile(
    r"\b(?:AgentEvent|ChatEvent|ChatResponse|ChatStreamDelta|EventFrame)\b"
)
FORBIDDEN_CHAT_ENTRY_RENDER_STATE = (
    "render_key",
    "cached_lines",
    "cached_width",
    "heading_cache",
    "ToolHeadingCache",
    "DetailToggleHitArea",
)
FORBIDDEN_WORKSPACE_RENDER_FIELDS = (
    "hovered_tab",
    "tab_hit_areas",
    "pane_hit_areas",
)
GUI_PURE_MODEL_FORBIDDEN = (
    "gpui",
    "koteli_client",
    "tokio::",
    "std::fs",
    "std::env",
)
CFG_TEST_ATTRIBUTE = re.compile(r"(?m)^[ \t]*#\[cfg\(test\)\]")
RUST_COMMENT = re.compile(r"//[^\n]*|/\*.*?\*/", re.S)


def production_part(source: str) -> str:
    """The source before its first `#[cfg(test)]` attribute.

    WHY line-anchored: a doc comment that mentions the attribute must not end
    the production part early and hide the code after it from every check.
    """
    match = CFG_TEST_ATTRIBUTE.search(source)
    return source if match is None else source[: match.start()]


def without_comments(source: str) -> str:
    """`source` with its comments blanked, keeping line numbers."""
    return RUST_COMMENT.sub(lambda match: "\n" * match.group(0).count("\n"), source)


def cargo_metadata() -> dict[str, object]:
    result = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
        check=False,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        print(result.stderr, file=sys.stderr)
        raise SystemExit("cargo metadata failed")
    return json.loads(result.stdout)


def workspace_dependency_graph(
    metadata: dict[str, object],
) -> dict[str, set[str]]:
    workspace_members = set(metadata["workspace_members"])
    packages = metadata["packages"]
    workspace_packages = {
        package["name"]: package
        for package in packages
        if package["id"] in workspace_members
    }
    workspace_names = set(workspace_packages)
    # WHY: only production edges constrain the layering. cargo reports `kind:
    # null` for [dependencies] and "dev"/"build" otherwise; judging a
    # dev-dependency by the production map would forbid legitimate integration
    # tests (e.g. kotelid exercising its own server through the real client).
    return {
        name: {
            dependency["name"]
            for dependency in package["dependencies"]
            if dependency["name"] in workspace_names
            and dependency.get("kind") is None
        }
        for name, package in workspace_packages.items()
    }


def dependency_errors(graph: dict[str, set[str]]) -> list[str]:
    errors: list[str] = []
    missing = ALLOWED_INTERNAL_DEPENDENCIES.keys() - graph.keys()
    for package in sorted(missing):
        errors.append(f"required workspace package is missing: {package}")

    observed_debt: set[tuple[str, str]] = set()
    for package, allowed in ALLOWED_INTERNAL_DEPENDENCIES.items():
        unexpected = graph.get(package, set()) - allowed
        for dependency in sorted(unexpected):
            edge = (package, dependency)
            if edge in KNOWN_BOUNDARY_DEBT:
                observed_debt.add(edge)
                continue
            errors.append(f"{package} must not depend on {dependency}")

    # Ratchet: a debt entry that no longer describes a real edge must be
    # deleted, otherwise the list silently stops shrinking and the next
    # regression hides behind a stale exemption.
    for edge, reason in sorted(KNOWN_BOUNDARY_DEBT.items()):
        if edge in observed_debt:
            continue
        package, dependency = edge
        errors.append(
            f"stale KNOWN_BOUNDARY_DEBT entry {package} -> {dependency}: the "
            f"dependency is gone, so remove the entry ({reason})"
        )
    return errors


def wire_dto_ownership_errors() -> list[str]:
    """Keep wire DTOs owned by koteli-protocol rather than koteli-shared.

    The definitions used to live in `koteli_shared::protocol` behind re-export
    stubs, justified as avoiding a crate cycle that the edge direction made
    impossible. Consumers importing the old path is no longer expressible -- the
    module is gone, so the compiler rejects it. What is still expressible, and
    what this guards, is putting transport types back into the base crate.
    """
    compat_module = ROOT / "crates/shared/src/protocol"
    if not (compat_module.exists() or (compat_module.with_suffix(".rs")).exists()):
        return []
    return [
        (
            "crates/shared/src/protocol reintroduces wire DTOs in the base crate; "
            "transport contracts belong to koteli-protocol, which already depends "
            "on koteli-shared"
        )
    ]


def source_import_errors() -> list[str]:
    errors: list[str] = []
    for relative_root, forbidden_imports in FORBIDDEN_SOURCE_IMPORTS:
        source_root = ROOT / relative_root
        for path in source_root.rglob("*.rs"):
            source = path.read_text(encoding="utf-8")
            for forbidden in forbidden_imports:
                if forbidden in source:
                    display_path = path.relative_to(ROOT).as_posix()
                    errors.append(f"{display_path} imports forbidden boundary {forbidden}")
    return errors


def raw_rpc_method_errors() -> list[str]:
    """Keep production request-method spellings owned by protocol::RpcMethod."""
    errors: list[str] = []
    canonical = ROOT / "crates/protocol/src/method.rs"
    for source_root in (ROOT / "crates", ROOT / "apps"):
        for path in source_root.rglob("*.rs"):
            if path == canonical:
                continue
            source = path.read_text(encoding="utf-8")
            production_source = production_part(source)
            for match in RAW_RPC_METHOD.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                if (display_path, match.group(0)) in RAW_RPC_METHOD_EXEMPTIONS:
                    continue
                errors.append(
                    f"{display_path}:{line} contains raw RPC method {match.group(0)}; "
                    "use koteli_protocol::RpcMethod"
                )
    return errors


def human_task_creation_errors() -> list[str]:
    """Only agents create tasks (ADR-0012): no human-facing surface may.

    The executables and the client library are where humans reach the daemon,
    so their production code must not submit, build, or request a task.
    """
    errors: list[str] = []
    for source_root in (ROOT / "apps", ROOT / "crates" / "client"):
        for path in source_root.rglob("*.rs"):
            if "tests" in path.relative_to(source_root).parts:
                continue
            source = path.read_text(encoding="utf-8")
            production_source = without_comments(production_part(source))
            for match in HUMAN_TASK_CREATION.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} names {match.group(0)}; only agents create "
                    "tasks (ADR-0012), so humans ask a chat instead"
                )
    return errors


def production_mock_type_errors() -> list[str]:
    """Keep production implementations named for behavior rather than fakes."""
    errors: list[str] = []
    source_root = ROOT / "crates" / "infrastructure" / "src"
    for path in source_root.rglob("*.rs"):
        relative_parts = path.relative_to(source_root).parts
        if "test_support" in relative_parts or path.name == "tests.rs":
            continue
        source = path.read_text(encoding="utf-8")
        production_source = production_part(source)
        for match in PRODUCTION_MOCK_TYPE.finditer(production_source):
            line = production_source.count("\n", 0, match.start()) + 1
            display_path = path.relative_to(ROOT).as_posix()
            errors.append(
                f"{display_path}:{line} declares production type "
                f"{match.group(1)}; move fakes under cfg(test)/test_support"
            )
    return errors


def removed_infrastructure_path_errors() -> list[str]:
    """Prevent reintroduction of the pre-Phase-5 adapter module paths."""
    errors: list[str] = []
    for source_root in (ROOT / "crates", ROOT / "apps"):
        for path in source_root.rglob("*.rs"):
            source = path.read_text(encoding="utf-8")
            for removed_path in REMOVED_INFRASTRUCTURE_PATHS:
                if removed_path in source:
                    display_path = path.relative_to(ROOT).as_posix()
                    errors.append(
                        f"{display_path} imports removed infrastructure path "
                        f"{removed_path}"
                    )
    return errors


def agent_composition_errors() -> list[str]:
    """Keep provider and runtime composition out of agent behavior."""
    errors: list[str] = []
    agents_root = ROOT / "crates" / "agents" / "src"
    for path in agents_root.rglob("*.rs"):
        source = path.read_text(encoding="utf-8")
        production_source = production_part(source)
        for pattern, explanation in (
            (
                REMOVED_AGENT_SYMBOL,
                "uses a removed Phase 6 agent/factory symbol",
            ),
            (
                AGENT_PROVIDER_LOOKUP,
                "performs provider credential/backend lookup in koteli-agents",
            ),
        ):
            for match in pattern.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} {explanation}: {match.group(0)}"
                )
    return errors


def client_endpoint_errors() -> list[str]:
    """Keep Phase 8 endpoint identity and strict framing boundaries intact."""
    errors: list[str] = []
    removed_transport = ROOT / "crates" / "client" / "src" / "transport.rs"
    if removed_transport.exists():
        errors.append(
            "crates/client/src/transport.rs reintroduces removed client framing wrappers"
        )

    client_root = ROOT / "crates" / "client" / "src"
    for path in client_root.rglob("*.rs"):
        source = path.read_text(encoding="utf-8")
        production_source = production_part(source)
        for match in REMOVED_CLIENT_SYMBOL.finditer(production_source):
            line = production_source.count("\n", 0, match.start()) + 1
            display_path = path.relative_to(ROOT).as_posix()
            errors.append(
                f"{display_path}:{line} uses removed Phase 8 client symbol "
                f"{match.group(0)}"
            )

    for source_root in (ROOT / "crates", ROOT / "apps"):
        for path in source_root.rglob("*.rs"):
            source = path.read_text(encoding="utf-8")
            production_source = production_part(source)
            for match in PORT_ONLY_DAEMON_CONNECTION.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} drops daemon host identity: "
                    f"{match.group(0)}"
                )

    return errors


def cli_composition_errors() -> list[str]:
    """Keep Phase 9 CLI code as an adapter over application composition."""
    errors: list[str] = []
    cli_root = ROOT / "apps" / "cli" / "src"
    for path in cli_root.rglob("*.rs"):
        source = path.read_text(encoding="utf-8")
        production_source = production_part(source)
        for match in CLI_RUNTIME_ASSEMBLY.finditer(production_source):
            line = production_source.count("\n", 0, match.start()) + 1
            display_path = path.relative_to(ROOT).as_posix()
            errors.append(
                f"{display_path}:{line} assembles runtime infrastructure in the CLI: "
                f"{match.group(0)}"
            )

        if path.parent.name == "commands":
            for match in COMMAND_LEVEL_PROCESS_EXIT.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} exits the process below the binary root"
                )

    init_path = cli_root / "commands" / "init.rs"
    init_source = init_path.read_text(encoding="utf-8") if init_path.exists() else ""
    for symbol in REQUIRED_CLI_BOOTSTRAP_SYMBOLS:
        if symbol not in init_source:
            errors.append(
                "apps/cli/src/commands/init.rs must delegate through "
                f"koteli-application::{symbol}"
            )
    return errors


def tui_boundary_errors() -> list[str]:
    """Keep Phase 10 effects, persistence, and frame state out of TUI domain/view code."""
    errors: list[str] = []
    tui_root = ROOT / "apps" / "tui" / "src"

    for relative_path in REMOVED_TUI_PROTOTYPE_PATHS:
        if (ROOT / relative_path).exists():
            errors.append(f"{relative_path} reintroduces a removed Phase 10 prototype")

    view_root = tui_root / "view"
    for path in view_root.rglob("*.rs"):
        source = path.read_text(encoding="utf-8")
        production_source = production_part(source)
        for forbidden in ("SessionStore", "ShellSession"):
            if forbidden in production_source:
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path} imports persistence/runtime type {forbidden}; "
                    "render an immutable snapshot instead"
                )

    for relative_root in ("model", "view", "update"):
        source_root = tui_root / relative_root
        for path in source_root.rglob("*.rs"):
            # WHY: a `tests.rs` is a `#[cfg(test)] mod tests;` body with no
            # attribute of its own for `production_part` to cut at.
            if path.name in ("test_support.rs", "tests.rs"):
                continue
            source = path.read_text(encoding="utf-8")
            production_source = production_part(source)
            for match in TUI_FILESYSTEM_IO.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} performs filesystem I/O below the TUI "
                    f"app/service boundary: {match.group(0)}"
                )

    entry_path = tui_root / "model" / "chat" / "entry.rs"
    entry_source = entry_path.read_text(encoding="utf-8")
    entry_production = production_part(entry_source)
    for forbidden in FORBIDDEN_CHAT_ENTRY_RENDER_STATE:
        if forbidden in entry_production:
            errors.append(
                "apps/tui/src/model/chat/entry.rs stores render-only state "
                f"{forbidden}; keep it in RenderState"
            )

    workspace_path = tui_root / "model" / "chat" / "workspace.rs"
    workspace_source = workspace_path.read_text(encoding="utf-8")
    workspace_production = production_part(workspace_source)
    workspace_struct = re.search(
        r"pub struct ChatWorkspace\s*\{(?P<body>.*?)^\}",
        workspace_production,
        flags=re.MULTILINE | re.DOTALL,
    )
    if workspace_struct is None:
        errors.append("apps/tui/src/model/chat/workspace.rs is missing ChatWorkspace")
    else:
        workspace_fields = workspace_struct.group("body")
        for forbidden in FORBIDDEN_WORKSPACE_RENDER_FIELDS:
            if forbidden in workspace_fields:
                errors.append(
                    "ChatWorkspace stores frame-derived field "
                    f"{forbidden}; keep it in ChatWorkspaceRenderState"
                )

    for source_root in (ROOT / "crates", ROOT / "apps"):
        for path in source_root.rglob("*.rs"):
            source = path.read_text(encoding="utf-8")
            if not CHAT_CHANNEL_MARKER.search(source):
                continue
            for match in UNBOUNDED_CHANNEL.finditer(source):
                line = source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} uses {match.group(0)} in a chat/event "
                    "flow; use the bounded Phase 10 channel capacities"
                )

    return errors


def gui_boundary_errors() -> list[str]:
    """Keep Phase 11 GUI state pure and event forwarding bounded."""
    errors: list[str] = []
    gui_root = ROOT / "apps" / "gui" / "src"
    # WHY graph.rs too: the reducer computes canvas layout and drags with it.
    for pure in ("model.rs", "graph.rs"):
        pure_path = gui_root / pure
        pure_source = pure_path.read_text(encoding="utf-8") if pure_path.exists() else ""
        for forbidden in GUI_PURE_MODEL_FORBIDDEN:
            if forbidden in pure_source:
                errors.append(
                    f"apps/gui/src/{pure} imports effect/runtime boundary "
                    f"{forbidden}; keep the reducer GPUI- and client-independent"
                )

    app_path = gui_root / "app.rs"
    app_source = app_path.read_text(encoding="utf-8") if app_path.exists() else ""
    if "DaemonClient" in app_source or "koteli_client" in app_source:
        errors.append(
            "apps/gui/src/app.rs imports client infrastructure directly; route daemon "
            "operations and streams through the Phase 11 gateway"
        )

    for path in gui_root.rglob("*.rs"):
        source = path.read_text(encoding="utf-8")
        production_source = production_part(source)
        for match in UNBOUNDED_CHANNEL.finditer(production_source):
            line = production_source.count("\n", 0, match.start()) + 1
            display_path = path.relative_to(ROOT).as_posix()
            errors.append(
                f"{display_path}:{line} uses {match.group(0)} in the GUI; "
                "use the bounded Phase 11 event channel"
            )
    return errors


def port_implementation_errors() -> list[str]:
    """Keep system-owned core ports implemented below the executable layer."""
    errors: list[str] = []
    observed_debt: set[str] = set()
    for path in (ROOT / "apps").rglob("*.rs"):
        relative_parts = path.relative_to(ROOT).parts
        if "tests" in relative_parts or path.name in (
            "test_support.rs",
            "tests.rs",
        ):
            continue
        source = path.read_text(encoding="utf-8")
        production_source = production_part(source)
        match = PORT_IMPL.search(production_source)
        if match is None:
            continue
        display_path = path.relative_to(ROOT).as_posix()
        if display_path in KNOWN_PORT_IMPL_DEBT:
            observed_debt.add(display_path)
            continue
        line = production_source.count("\n", 0, match.start()) + 1
        errors.append(
            f"{display_path}:{line} implements a system-owned core port "
            f"({match.group(0).strip()}); consume the application service "
            "instead of re-implementing the adapter"
        )

    for display_path, reason in sorted(KNOWN_PORT_IMPL_DEBT.items()):
        if display_path not in observed_debt:
            errors.append(
                f"stale KNOWN_PORT_IMPL_DEBT entry {display_path}: the port "
                f"implementation is gone, so remove the entry ({reason})"
            )
    return errors


def semantic_boundary_errors() -> list[str]:
    """Keep the code-graph crate pure: parsing and graph queries only.

    WHY: the application owns reading the project and running CPU-bound
    parsing off the async runtime; the crate stays testable from strings.
    Its empty workspace-dependency set is enforced by the map above.
    """
    return pure_crate_errors(
        "semantic", SEMANTIC_IMPURE_API, "stays free of I/O and async runtimes"
    )


def graph_boundary_errors() -> list[str]:
    """Keep the agent graph model pure: events and task summaries in,
    nodes, views, and tree slots out; each client draws it.
    """
    return pure_crate_errors(
        "graph",
        GRAPH_IMPURE_API,
        "stays free of I/O, async runtimes, and UI toolkits",
    )


def pure_crate_errors(
    crate: str, impure_api: re.Pattern[str], promise: str
) -> list[str]:
    errors: list[str] = []
    crate_root = ROOT / "crates" / crate / "src"
    for path in sorted(crate_root.rglob("*.rs")):
        if path.name == "tests.rs":
            continue
        source = path.read_text(encoding="utf-8")
        # WHY without comments: docs may name `tokio::test` or `std::fs`
        # while describing what the code recognizes or avoids.
        production_source = without_comments(production_part(source))
        for match in impure_api.finditer(production_source):
            line = production_source.count("\n", 0, match.start()) + 1
            display_path = path.relative_to(ROOT).as_posix()
            errors.append(
                f"{display_path}:{line} uses {match.group(0)}; koteli-{crate} "
                f"{promise}"
            )
    return errors


def main() -> int:
    graph = workspace_dependency_graph(cargo_metadata())
    errors = dependency_errors(graph)
    errors.extend(wire_dto_ownership_errors())
    errors.extend(source_import_errors())
    errors.extend(raw_rpc_method_errors())
    errors.extend(production_mock_type_errors())
    errors.extend(human_task_creation_errors())
    errors.extend(removed_infrastructure_path_errors())
    errors.extend(agent_composition_errors())
    errors.extend(client_endpoint_errors())
    errors.extend(cli_composition_errors())
    errors.extend(tui_boundary_errors())
    errors.extend(gui_boundary_errors())
    errors.extend(port_implementation_errors())
    errors.extend(semantic_boundary_errors())
    errors.extend(graph_boundary_errors())

    if errors:
        print("Dependency boundary violations:", file=sys.stderr)
        for error in errors:
            print(f"- {error}", file=sys.stderr)
        return 1

    for package in ALLOWED_INTERNAL_DEPENDENCIES:
        dependencies = ", ".join(sorted(graph[package])) or "(none)"
        print(f"{package}: {dependencies}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
