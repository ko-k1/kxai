//! `assume` and `withdraw`: a code worker states what it relies on about
//! definitions it does not change, and takes it back (I-077, design:
//! `docs/semantic/cognitive-state.md`).
//!
//! WHY tools: the runtime already guards what a worker read, file by file;
//! what it relies on without reading (a signature in its code map, a fact
//! in its Semantic World section) only the worker knows. Each statement is
//! bound to the entity's version now, so a later change to it can be found
//! by comparing versions, not by asking a model.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use koteli_core::assumption::{
    ASSUME_TOOL, Assumption, AssumptionTally, EntityLookup, MAX_OPEN_ASSUMPTIONS,
    MAX_STATEMENT_CHARS, WITHDRAW_TOOL, resolve,
};
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};

/// What `assume` and `withdraw` share: the world they resolve names in and
/// the attempt's tally, bound once the attempt runs (it belongs to its
/// mailbox).
pub struct AssumptionTools {
    lookup: Arc<dyn EntityLookup>,
    tally: OnceLock<AssumptionTally>,
}

impl AssumptionTools {
    /// Tools resolving names through `lookup`.
    pub fn new(lookup: Arc<dyn EntityLookup>) -> Arc<Self> {
        Arc::new(Self {
            lookup,
            tally: OnceLock::new(),
        })
    }

    /// Bind the attempt's tally; a second call keeps the first.
    pub fn bind(&self, tally: AssumptionTally) {
        // WHY a second bind is ignored: one pair of tools serves one
        // attempt, whose mailbox binds it once.
        if self.tally.set(tally).is_err() {
            tracing::debug!("assumption tools already bound");
        }
    }

    /// The open assumptions of the attempt, as its worker hands them to a
    /// sub-task (I-078 decision 4); none before the attempt runs.
    pub fn handed_down(&self) -> Vec<koteli_shared::task::HandedAssumption> {
        self.tally
            .get()
            .map(AssumptionTally::handed_down)
            .unwrap_or_default()
    }

    /// `assume` and `withdraw`, for the worker's tool list.
    pub fn tools(self: &Arc<Self>) -> Vec<Arc<dyn Tool>> {
        vec![
            Arc::new(Assume(self.clone())),
            Arc::new(Withdraw(self.clone())),
        ]
    }

    fn tally(&self) -> Result<&AssumptionTally, ToolResult> {
        self.tally.get().ok_or_else(|| {
            ToolResult::Error("assumptions are not recorded for this attempt".into())
        })
    }

    async fn entity(&self, args: &Value) -> Result<(String, u64, u64), ToolResult> {
        let Some(about) = args.get("about").and_then(Value::as_str) else {
            return Err(ToolResult::Error("missing 'about' argument".into()));
        };
        let (world_version, table) = self.lookup.entities_now().await.map_err(|error| {
            ToolResult::Error(format!("the Semantic World could not be read: {error}"))
        })?;
        let entity = resolve(&table, about).map_err(ToolResult::Error)?;
        let entity_version = table
            .entities
            .get(&entity)
            .map_or(world_version, |record| record.version);
        Ok((entity, world_version, entity_version))
    }
}

fn shown(entity: &str) -> &str {
    entity
        .strip_prefix("rust:")
        .or_else(|| entity.strip_prefix("file:"))
        .unwrap_or(entity)
}

fn stated(assumption: &Assumption) -> String {
    format!(
        "Assumed ({}): {} at world v{}: \"{}\". If a change to it lands while you work, you \
         are told; then read it again and assume it again, or withdraw it.",
        assumption.id,
        shown(&assumption.entity),
        assumption.world_version,
        assumption.statement
    )
}

struct Assume(Arc<AssumptionTools>);

#[async_trait]
impl Tool for Assume {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: ASSUME_TOOL.into(),
            description: format!(
                "Record something your change relies on about a definition or file you do not \
                 change, for example a signature you call, a value you depend on, or that \
                 nothing else uses an item. koteli tells you if another change to it lands \
                 while you work. State only what your change would break without; at most \
                 {MAX_OPEN_ASSUMPTIONS} open at once. Calling it again for the same definition \
                 replaces the statement."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "about": {
                        "type": "string",
                        "description": "The definition as <path>::<name> (add #<kind> if several share the name, e.g. src/lib.rs::Calc#struct), or a whole file as <path>"
                    },
                    "statement": {
                        "type": "string",
                        "description": format!("What you rely on, in one line of at most {MAX_STATEMENT_CHARS} characters")
                    }
                },
                "required": ["about", "statement"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let tally = match self.0.tally() {
            Ok(tally) => tally,
            Err(refused) => return refused,
        };
        let Some(statement) = args.get("statement").and_then(Value::as_str) else {
            return ToolResult::Error("missing 'statement' argument".into());
        };
        let (entity, world_version, entity_version) = match self.0.entity(&args).await {
            Ok(found) => found,
            Err(refused) => return refused,
        };
        match tally.state(entity, statement, world_version, entity_version) {
            Ok(assumption) => ToolResult::Text(stated(&assumption)),
            Err(reason) => ToolResult::Error(format!("assume refused: {reason}")),
        }
    }
}

struct Withdraw(Arc<AssumptionTools>);

#[async_trait]
impl Tool for Withdraw {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: WITHDRAW_TOOL.into(),
            description: "Take back an assumption you stated with assume, when your change no \
                          longer relies on it."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "about": {
                        "type": "string",
                        "description": "The definition or file, as you named it to assume"
                    }
                },
                "required": ["about"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let tally = match self.0.tally() {
            Ok(tally) => tally,
            Err(refused) => return refused,
        };
        let (entity, _, _) = match self.0.entity(&args).await {
            Ok(found) => found,
            Err(refused) => return refused,
        };
        match tally.withdraw(&entity) {
            Ok(assumption) => ToolResult::Text(format!(
                "Withdrew {}: {}.",
                assumption.id,
                shown(&assumption.entity)
            )),
            Err(reason) => ToolResult::Error(format!("withdraw refused: {reason}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_core::assumption::AssumptionState;
    use koteli_core::world::{
        EntityKind, EntityRecord, EntityTable, WORLD_FORMAT_VERSION, WorldError,
    };
    use koteli_shared::id::TaskId;

    /// A world at version 12 holding one function last changed at 9.
    struct OneFunction;

    #[async_trait]
    impl EntityLookup for OneFunction {
        async fn entities_now(&self) -> Result<(u64, EntityTable), WorldError> {
            let mut table = EntityTable {
                format: WORLD_FORMAT_VERSION,
                entities: Default::default(),
            };
            table.entities.insert(
                "rust:src/config.rs::parse_config#function".into(),
                EntityRecord {
                    kind: EntityKind::RustSymbol,
                    path: "src/config.rs".into(),
                    span: Some((1, 3)),
                    hash: "h".into(),
                    version: 9,
                },
            );
            Ok((12, table))
        }
    }

    fn bound() -> (Arc<AssumptionTools>, AssumptionTally) {
        let tools = AssumptionTools::new(Arc::new(OneFunction));
        let tally = AssumptionTally::new(TaskId::new(), 0);
        tools.bind(tally.clone());
        (tools, tally)
    }

    async fn call(tools: &Arc<AssumptionTools>, name: &str, args: Value) -> ToolResult {
        let tool = tools
            .tools()
            .into_iter()
            .find(|tool| tool.def().name == name)
            .expect("offered");
        tool.call(args).await
    }

    #[tokio::test]
    async fn assume_records_the_definition_at_the_world_version_now() {
        let (tools, tally) = bound();
        let result = call(
            &tools,
            ASSUME_TOOL,
            json!({"about": "src/config.rs::parse_config", "statement": "returns Result<Config>"}),
        )
        .await;
        let ToolResult::Text(text) = result else {
            panic!("refused: {result:?}");
        };
        assert!(
            text.contains("src/config.rs::parse_config#function at world v12"),
            "{text}"
        );
        let recorded = tally.snapshot();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].entity,
            "rust:src/config.rs::parse_config#function"
        );
        assert_eq!(
            (recorded[0].world_version, recorded[0].entity_version),
            (12, 9)
        );
        assert_eq!(recorded[0].state, AssumptionState::Open);

        let withdrawn = call(
            &tools,
            WITHDRAW_TOOL,
            json!({"about": "src/config.rs::parse_config"}),
        )
        .await;
        assert!(matches!(withdrawn, ToolResult::Text(_)), "{withdrawn:?}");
        assert_eq!(tally.snapshot()[0].state, AssumptionState::Withdrawn);
    }

    #[tokio::test]
    async fn an_untracked_name_or_an_unbound_attempt_records_nothing() {
        let (tools, tally) = bound();
        let unknown = call(
            &tools,
            ASSUME_TOOL,
            json!({"about": "src/config.rs::missing", "statement": "exists"}),
        )
        .await;
        assert!(
            matches!(&unknown, ToolResult::Error(reason) if reason.contains("names no definition")),
            "{unknown:?}"
        );
        let missing = call(&tools, ASSUME_TOOL, json!({"about": "src/config.rs"})).await;
        assert!(matches!(missing, ToolResult::Error(_)));
        assert!(tally.snapshot().is_empty());

        let unbound = AssumptionTools::new(Arc::new(OneFunction));
        let refused = call(
            &unbound,
            ASSUME_TOOL,
            json!({"about": "src/config.rs::parse_config", "statement": "x"}),
        )
        .await;
        assert!(
            matches!(&refused, ToolResult::Error(reason) if reason.contains("not recorded")),
            "{refused:?}"
        );
    }
}
