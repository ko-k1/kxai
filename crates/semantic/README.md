# koteli-semantic

A syntactic code graph for Rust. `extract_rust` reads a file's tree-sitter
syntax tree into definitions and call sites; `CodeIndex` holds many files and
answers, through an `IndexView`, where a name is defined, which calls name
it, and who calls whom. Every call edge carries its provenance — how it was
matched — because syntax cannot resolve every name.

The crate is pure: no filesystem, network, process, or async runtime, which
the dependency-boundary check enforces. Callers supply file contents and
stamps; `koteli-application`'s code-graph service is the one consumer and
turns the index into the chat tools `find_symbol`, `find_references`,
`call_graph`, and `module_graph`.

See [Semantic indexing](../../docs/operations/semantic-indexing.md) and
[ADR-0007](../../docs/adr/0007-syntactic-code-graph.md).
