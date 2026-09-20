# koteli-semantic

`koteli-semantic` is an experimental, non-publishable contract crate. It is
included in workspace validation so its API cannot silently decay, but no
production package may depend on it.

The graph and symbol-table collections are usable in-memory data structures.
Parsing, indexing, impact analysis, and cache serialization are deliberately
unsupported until a later phase defines real semantics. Those APIs return
`ExperimentalError::NotImplemented`; an empty value is never used to represent
successful semantic analysis.
