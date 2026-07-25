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
    "kxai-shared": set(),
    "kxai-core": {"kxai-shared"},
    "kxai-protocol": {"kxai-shared"},
    "kxai-client": {"kxai-shared", "kxai-protocol"},
    "kxai-infrastructure": {"kxai-shared", "kxai-core"},
    "kxai-agents": {"kxai-shared", "kxai-core"},
    "kxai-application": {
        "kxai-shared",
        "kxai-core",
        "kxai-protocol",
        "kxai-client",
        "kxai-infrastructure",
        "kxai-agents",
    },
}

# Metadata cannot identify which module supplied a symbol. These narrow source
# checks protect the Phase 3 composition boundaries that matter at symbol level.
FORBIDDEN_SOURCE_IMPORTS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("crates/agents/src", ("kxai_infrastructure",)),
    ("crates/infrastructure/src", ("kxai_client", "kxai_protocol")),
    ("crates/client/src", ("kxai_shared::protocol",)),
    ("crates/core/src", ("kxai_shared::protocol",)),
    ("crates/agents/src", ("kxai_shared::protocol",)),
    ("crates/infrastructure/src", ("kxai_shared::protocol",)),
    ("crates/application/src", ("kxai_shared::protocol",)),
    ("apps/cli/src", ("kxai_shared::protocol",)),
    ("apps/kxaid/src", ("kxai_shared::protocol",)),
    ("apps/tui/src", ("kxai_shared::protocol",)),
    ("apps/gui/src", ("kxai_shared::protocol",)),
    ("apps/kxaid/src", ("kxai_client::transport",)),
    ("apps/kxaid/src", ("kxai_core", "kxai_infrastructure")),
    ("apps/tui/src/model", ("kxai_infrastructure",)),
    ("apps/tui/src/view", ("kxai_infrastructure",)),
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
PRODUCTION_MOCK_TYPE = re.compile(
    r"\b(?:struct|enum|union|trait|type)\s+(Mock[A-Za-z0-9_]*)\b"
)
REMOVED_INFRASTRUCTURE_PATHS = (
    "kxai_infrastructure::capability",
    "kxai_infrastructure::chat",
    "kxai_infrastructure::chat_tools",
    "kxai_infrastructure::fs_repo",
    "kxai_infrastructure::llm",
    "kxai_infrastructure::sandbox",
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
    return {
        name: {
            dependency["name"]
            for dependency in package["dependencies"]
            if dependency["name"] in workspace_names
        }
        for name, package in workspace_packages.items()
    }


def dependency_errors(graph: dict[str, set[str]]) -> list[str]:
    errors: list[str] = []
    missing = ALLOWED_INTERNAL_DEPENDENCIES.keys() - graph.keys()
    for package in sorted(missing):
        errors.append(f"required workspace package is missing: {package}")

    for package, allowed in ALLOWED_INTERNAL_DEPENDENCIES.items():
        unexpected = graph.get(package, set()) - allowed
        for dependency in sorted(unexpected):
            errors.append(f"{package} must not depend on {dependency}")
    return errors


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
            production_source = source.split("#[cfg(test)]", maxsplit=1)[0]
            for match in RAW_RPC_METHOD.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} contains raw RPC method {match.group(0)}; "
                    "use kxai_protocol::RpcMethod"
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
        production_source = source.split("#[cfg(test)]", maxsplit=1)[0]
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
        production_source = source.split("#[cfg(test)]", maxsplit=1)[0]
        for pattern, explanation in (
            (
                REMOVED_AGENT_SYMBOL,
                "uses a removed Phase 6 agent/factory symbol",
            ),
            (
                AGENT_PROVIDER_LOOKUP,
                "performs provider credential/backend lookup in kxai-agents",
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
        production_source = source.split("#[cfg(test)]", maxsplit=1)[0]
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
            production_source = source.split("#[cfg(test)]", maxsplit=1)[0]
            for match in PORT_ONLY_DAEMON_CONNECTION.finditer(production_source):
                line = production_source.count("\n", 0, match.start()) + 1
                display_path = path.relative_to(ROOT).as_posix()
                errors.append(
                    f"{display_path}:{line} drops daemon host identity: "
                    f"{match.group(0)}"
                )

    return errors


def main() -> int:
    graph = workspace_dependency_graph(cargo_metadata())
    errors = dependency_errors(graph)
    errors.extend(source_import_errors())
    errors.extend(raw_rpc_method_errors())
    errors.extend(production_mock_type_errors())
    errors.extend(removed_infrastructure_path_errors())
    errors.extend(agent_composition_errors())
    errors.extend(client_endpoint_errors())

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
