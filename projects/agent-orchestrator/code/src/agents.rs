//! Agent pool assembly + first-class Agent definitions (planner and workers).
//!
//! The orchestrator is an application layer: it only depends on the Agent
//! abstraction (`super_agent_agent::Agent`, `AgentRegistry`, `AgentJob`) and
//! configures its one concrete backend, `acp_agent::AcpAgent`. ACP details stay
//! behind that crate.
//!
//! Both planner and worker are `AgentDefinition`s over the same pool. A job's
//! role decides what the Agent is asked to do, not which abstraction is used.

use std::{collections::BTreeMap, path::Path};

use acp_agent::{AcpAgent, AcpAgentSpec};
use serde::Deserialize;
use serde_json::{Value, json};
use super_agent_agent::{Agent, AgentRegistry};
use super_agent_contracts::{AGENT_SPI, AgentDefinition, AgentRole};

use crate::Config;

pub const DEFAULT_ACP_AGENT: &str = "opencode";
pub const ACP_DRIVER: &str = "acp";

/// Additional ACP agents listed in `ACP_AGENTS_CONFIG`:
/// `{ "default_agent": "acp:opencode", "fallbacks": [...], "agents": [AcpAgentSpec...] }`.
/// A bare array of `AcpAgentSpec` is also accepted.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentConfigFile {
    #[serde(default)]
    pub default_agent: Option<String>,
    #[serde(default)]
    pub fallbacks: Option<Vec<String>>,
    #[serde(default)]
    pub agents: Vec<AcpAgentSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AgentConfigShape {
    File(AgentConfigFile),
    List(Vec<AcpAgentSpec>),
}

impl AgentConfigShape {
    fn into_file(self) -> AgentConfigFile {
        match self {
            AgentConfigShape::File(file) => file,
            AgentConfigShape::List(agents) => AgentConfigFile {
                agents,
                ..Default::default()
            },
        }
    }
}

/// Parse a comma/whitespace separated agent binding list. Empty / `off` /
/// `none` / `-` mean "no fallbacks".
pub fn parse_agent_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed == "-"
    {
        return Vec::new();
    }
    trimmed
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn endpoint_enabled(url: &str) -> bool {
    let trimmed = url.trim();
    !(trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed == "0")
}

fn load_config_file(path: &Path) -> AgentConfigFile {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<AgentConfigShape>(&text) {
            Ok(shape) => shape.into_file(),
            Err(err) => {
                eprintln!(
                    "[orchestrator] invalid ACP_AGENTS_CONFIG {}: {err}",
                    path.display()
                );
                AgentConfigFile::default()
            }
        },
        Err(err) => {
            eprintln!(
                "[orchestrator] cannot read ACP_AGENTS_CONFIG {}: {err}",
                path.display()
            );
            AgentConfigFile::default()
        }
    }
}

fn display_name(agent: &str) -> String {
    match agent.to_ascii_lowercase().as_str() {
        "opencode" => "OpenCode".into(),
        "codex" | "codex-acp" => "Codex".into(),
        "dsh" => "DSH".into(),
        "kode" | "kode-acp" => "Kode".into(),
        "mock" => "Mock ACP".into(),
        other => other.to_string(),
    }
}

/// First-class Agent definitions exposed by `/api/agents` and used to build
/// planner/worker jobs.
#[derive(Debug, Clone)]
pub struct AgentCatalog {
    pub definitions: Vec<AgentDefinition>,
    pub planner: AgentDefinition,
    pub workers: Vec<AgentDefinition>,
}

impl AgentCatalog {
    pub fn planner(&self) -> &AgentDefinition {
        &self.planner
    }

    pub fn workers(&self) -> &[AgentDefinition] {
        &self.workers
    }

    pub fn worker_for_runtime(&self, runtime: &str) -> Option<&AgentDefinition> {
        self.workers.iter().find(|w| w.runtime == runtime)
    }

    /// Instructions of the default worker definition (if configured).
    pub fn default_worker_instructions(&self, default_runtime: Option<&str>) -> Option<String> {
        let worker = default_runtime
            .and_then(|rt| self.worker_for_runtime(rt))
            .or_else(|| self.workers.first())?;
        (!worker.instructions.trim().is_empty()).then(|| worker.instructions.clone())
    }
}

/// Build the Agent pool (registry + definitions) from orchestrator config.
pub fn build(config: &Config) -> (AgentRegistry, AgentCatalog) {
    let gateway_base = config
        .acp_gateway_url
        .as_deref()
        .map(str::trim)
        .filter(|s| endpoint_enabled(s));
    let file = config
        .agent_config
        .as_deref()
        .map(load_config_file)
        .unwrap_or_default();

    let planner_agent = {
        let raw = config.planner_agent.trim();
        if raw.is_empty() {
            DEFAULT_ACP_AGENT
        } else {
            raw
        }
    }
    .to_string();
    let worker_agent = {
        let raw = config.worker_agent.trim();
        if raw.is_empty() {
            DEFAULT_ACP_AGENT
        } else {
            raw
        }
    }
    .to_string();

    // Built-in ACP agent bindings for the configured planner and worker
    // adapters; config file agents are appended (and may specialize built-ins).
    let mut specs: Vec<AcpAgentSpec> = Vec::new();
    if gateway_base.is_some() {
        let mut worker_spec = AcpAgentSpec::for_agent(worker_agent.clone());
        worker_spec.model = config.worker_model.clone();
        worker_spec.instructions = config.worker_instructions.clone();
        specs.push(worker_spec);
        if planner_agent != worker_agent {
            let mut planner_spec = AcpAgentSpec::for_agent(planner_agent.clone());
            planner_spec.model = config.planner_model.clone();
            planner_spec.instructions = config.planner_instructions.clone();
            specs.push(planner_spec);
        }
    }
    for spec in &file.agents {
        let agent = spec.agent.trim();
        if agent.is_empty() {
            eprintln!("[orchestrator] ignoring ACP agent entry with empty agent id");
            continue;
        }
        if let Some(existing) = specs.iter_mut().find(|s| s.agent.trim() == agent) {
            // File entry specializes the built-in binding (name/description/
            // model/instructions/base_url/timeout).
            let builtin_model = existing.model.clone();
            let builtin_instructions = existing.instructions.clone();
            *existing = spec.clone();
            if existing.model.is_none() {
                existing.model = builtin_model;
            }
            if existing.instructions.is_none() {
                existing.instructions = builtin_instructions;
            }
        } else {
            specs.push(spec.clone());
        }
    }

    let mut registry = AgentRegistry::new();
    let mut spec_by_agent: BTreeMap<String, AcpAgentSpec> = BTreeMap::new();
    if let Some(base) = gateway_base {
        let mut seen = Vec::new();
        for spec in specs {
            let agent = spec.agent.trim().to_string();
            if agent.is_empty() || seen.contains(&agent) {
                continue;
            }
            seen.push(agent.clone());
            let base_url = spec
                .base_url
                .clone()
                .filter(|b| endpoint_enabled(b))
                .unwrap_or_else(|| base.to_string());
            match AcpAgent::new(spec.clone(), &base_url) {
                Ok(agent_impl) => {
                    spec_by_agent.insert(agent, spec);
                    registry.register(std::sync::Arc::new(agent_impl) as std::sync::Arc<dyn Agent>);
                }
                Err(err) => {
                    eprintln!("[orchestrator] ACP agent `acp:{agent}` not registered: {err}")
                }
            }
        }
    }

    let default_agent = config
        .default_agent
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            file.default_agent
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| gateway_base.map(|_| format!("{ACP_DRIVER}:{worker_agent}")));
    let fallbacks = match &config.agent_fallbacks {
        Some(list) => list.clone(),
        None => file.fallbacks.clone().unwrap_or_default(),
    };
    if let Some(default) = &default_agent {
        registry.set_default(default);
    }
    registry.set_fallbacks(fallbacks);
    if let Some(default) = registry.default_agent()
        && !registry.has(default)
    {
        eprintln!(
            "[orchestrator] default agent `{default}` is not registered (registered: {})",
            registry.ids().join(", ")
        );
    }

    let catalog = build_catalog(config, &planner_agent, &registry, &spec_by_agent);
    (registry, catalog)
}

fn build_catalog(
    config: &Config,
    planner_agent: &str,
    registry: &AgentRegistry,
    spec_by_agent: &BTreeMap<String, AcpAgentSpec>,
) -> AgentCatalog {
    let planner = AgentDefinition {
        id: format!("planner:{planner_agent}"),
        name: format!("{} Planner Agent", display_name(planner_agent)),
        role: AgentRole::Planner,
        runtime: format!("{ACP_DRIVER}:{planner_agent}"),
        agent: planner_agent.to_string(),
        model: config.planner_model.clone(),
        description: "Plans the conversation: reads chat history + shared context and decides reply / confirm / executable DAG plan.".into(),
        instructions: config.planner_instructions.clone().unwrap_or_default(),
        shared_context: true,
    };

    let mut workers = Vec::new();
    let mut seen_agents = Vec::new();
    for descriptor in registry.descriptors() {
        if seen_agents.contains(&descriptor.agent) {
            continue;
        }
        seen_agents.push(descriptor.agent.clone());
        let spec = spec_by_agent.get(&descriptor.agent);
        let instructions = spec
            .and_then(|s| s.instructions.clone())
            .unwrap_or_else(|| config.worker_instructions.clone().unwrap_or_default());
        // Shared agent binding: worker model comes from ACP_WORKER_MODEL or
        // the descriptor; planner model remains separate in its own definition.
        let model = descriptor
            .model
            .clone()
            .or_else(|| config.worker_model.clone());
        workers.push(AgentDefinition {
            id: format!("worker:{}", descriptor.agent),
            name: format!("{} Worker Agent", display_name(&descriptor.agent)),
            role: AgentRole::Worker,
            runtime: descriptor.id.clone(),
            agent: descriptor.agent.clone(),
            model,
            description: format!(
                "{} — executes one WorkItem in the shared per-root workspace using the shared context board.",
                descriptor.description
            ),
            instructions,
            shared_context: true,
        });
    }

    let mut definitions = Vec::with_capacity(workers.len() + 1);
    definitions.push(planner.clone());
    definitions.extend(workers.iter().cloned());
    AgentCatalog {
        definitions,
        planner,
        workers,
    }
}

/// Compact summary for `/health` and startup logs.
pub fn summary(registry: &AgentRegistry) -> Value {
    json!({
        "spi": AGENT_SPI,
        "driver": ACP_DRIVER,
        "default_agent": registry.default_agent(),
        "fallbacks": registry.fallbacks(),
        "registered": registry.ids(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use crate::Config;

    fn base_config() -> Config {
        let mut config =
            Config::for_tests("http://127.0.0.1:1".into(), "http://127.0.0.1:2".into());
        config.acp_gateway_url = Some("http://127.0.0.1:8085".into());
        config.worker_agent = "opencode".into();
        config.planner_agent = "opencode".into();
        config
    }

    fn temp_file(tag: &str, content: Value) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "orch-agents-{tag}-{}",
            super_agent_contracts::new_id("t")
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agents.json");
        std::fs::write(&path, serde_json::to_string_pretty(&content).unwrap()).unwrap();
        path
    }

    #[test]
    fn defaults_build_planner_and_worker_definitions_over_same_acp_agent() {
        let config = base_config();
        let (registry, catalog) = build(&config);
        assert_eq!(registry.default_agent(), Some("acp:opencode"));
        assert!(registry.fallbacks().is_empty());
        assert_eq!(registry.ids(), vec!["acp:opencode"]);
        let descriptor = registry.descriptors().into_iter().next().unwrap();
        assert_eq!(descriptor.id, "acp:opencode");
        assert_eq!(descriptor.kind, "acp");
        assert_eq!(descriptor.agent, "opencode");
        assert_eq!(descriptor.name, "OpenCode (ACP)");
        assert_eq!(
            descriptor.endpoint.as_deref(),
            Some("http://127.0.0.1:8085")
        );

        assert_eq!(catalog.definitions.len(), 2);
        assert_eq!(catalog.planner.role, AgentRole::Planner);
        assert_eq!(catalog.planner.id, "planner:opencode");
        assert_eq!(catalog.planner.runtime, "acp:opencode");
        assert!(catalog.planner.shared_context);
        assert_eq!(catalog.workers.len(), 1);
        assert_eq!(catalog.workers[0].role, AgentRole::Worker);
        assert_eq!(catalog.workers[0].id, "worker:opencode");
        assert_eq!(catalog.workers[0].runtime, "acp:opencode");
        assert!(catalog.workers[0].shared_context);
        assert_eq!(
            catalog.default_worker_instructions(registry.default_agent()),
            None
        );

        // With ACP gateway disabled there is no executable Agent at all.
        let mut no_gateway = base_config();
        no_gateway.acp_gateway_url = None;
        let (registry, catalog) = build(&no_gateway);
        assert!(registry.is_empty());
        assert_eq!(registry.default_agent(), None);
        assert_eq!(catalog.workers.len(), 0);
        assert_eq!(catalog.planner.runtime, "acp:opencode");
    }

    #[test]
    fn config_file_adds_agents_and_environment_selects_default_and_fallbacks() {
        let cfg_path = temp_file(
            "cfg",
            json!({
                "agents": [
                    {"agent": "dsh", "name": "DSH (ACP)", "description": "DeepSeek Harness via ACP", "instructions": "dsh persona"},
                    {"agent": "codex", "model": "codex-mini"}
                ]
            }),
        );
        let mut config = base_config();
        config.agent_config = Some(cfg_path);
        let (registry, catalog) = build(&config);
        let ids = registry.ids();
        assert!(ids.contains(&"acp:opencode".to_string()));
        assert!(ids.contains(&"acp:dsh".to_string()));
        assert!(ids.contains(&"acp:codex".to_string()));
        assert_eq!(catalog.workers.len(), 3);
        let dsh = catalog.workers.iter().find(|w| w.agent == "dsh").unwrap();
        assert_eq!(dsh.instructions, "dsh persona");
        let codex = catalog.workers.iter().find(|w| w.agent == "codex").unwrap();
        assert_eq!(codex.model.as_deref(), Some("codex-mini"));

        config.default_agent = Some("acp:codex".into());
        config.agent_fallbacks = Some(vec!["acp:dsh".into(), "acp:opencode".into()]);
        let (registry, _) = build(&config);
        assert_eq!(registry.default_agent(), Some("acp:codex"));
        assert_eq!(registry.fallbacks(), ["acp:dsh", "acp:opencode"]);
    }

    #[test]
    fn planner_definition_keeps_its_own_agent_model_and_instructions() {
        let mut config = base_config();
        config.planner_agent = "mock".into();
        config.planner_model = Some("planner-model".into());
        config.planner_instructions = Some("planner persona".into());
        config.worker_model = Some("worker-model".into());
        config.worker_instructions = Some("worker persona".into());
        config.worker_agent = "mock".into();
        let (registry, catalog) = build(&config);
        assert_eq!(registry.ids(), vec!["acp:mock"]);
        assert_eq!(catalog.planner.agent, "mock");
        assert_eq!(catalog.planner.model.as_deref(), Some("planner-model"));
        assert_eq!(catalog.planner.instructions, "planner persona");
        assert_eq!(catalog.planner.runtime, "acp:mock");
        assert_eq!(catalog.workers[0].model.as_deref(), Some("worker-model"));
        assert_eq!(catalog.workers[0].instructions, "worker persona");
        assert_eq!(
            catalog
                .default_worker_instructions(Some("acp:mock"))
                .as_deref(),
            Some("worker persona")
        );
        assert_eq!(summary(&registry)["spi"], "agent/v1");
        assert_eq!(summary(&registry)["default_agent"], "acp:mock");
        let _ = serde_json::to_value(&catalog.definitions).unwrap();
    }

    #[test]
    fn list_parser_and_bare_array_config() {
        assert_eq!(
            parse_agent_list("acp:codex, acp:dsh"),
            ["acp:codex", "acp:dsh"]
        );
        assert!(parse_agent_list("none").is_empty());
        assert!(parse_agent_list(" off ").is_empty());
        assert!(parse_agent_list("-").is_empty());
        assert!(parse_agent_list("  ").is_empty());

        let cfg_path = temp_file("list", json!([{"agent": "kode", "name": "Kode (ACP)"}]));
        let mut config = base_config();
        config.agent_config = Some(cfg_path);
        let (registry, catalog) = build(&config);
        assert!(registry.has("acp:kode"));
        assert_eq!(registry.default_agent(), Some("acp:opencode"));
        assert!(catalog.workers.iter().any(|w| w.agent == "kode"));
    }
}
