//! Role-based multi-model router (`omp`-inspired: `default`, `plan`, `task`, `advisor`, `smol`, `vision`, `designer`).

use crate::config::EmuConfig;
use emu_protocol::config_schema::{ModelRole, RoleModelAssignment, ThinkingEffort};

#[derive(Debug, Clone)]
pub struct ResolvedRoleTarget {
    pub role: ModelRole,
    pub provider_id: String,
    pub model_id: String,
    pub effort: ThinkingEffort,
    pub max_output_tokens: u32,
}

pub struct RoleRouter;

impl RoleRouter {
    pub fn resolve(cfg: &EmuConfig, role: ModelRole) -> ResolvedRoleTarget {
        if let Some(RoleModelAssignment {
            provider,
            model,
            effort,
            max_output_tokens,
        }) = cfg.roles.get(&role)
        {
            return ResolvedRoleTarget {
                role,
                provider_id: provider.clone(),
                model_id: model.clone(),
                effort: *effort,
                max_output_tokens: max_output_tokens.unwrap_or(cfg.max_output_tokens),
            };
        }

        // Fall back gracefully to default model with role-appropriate thinking effort.
        let effort = match role {
            ModelRole::Smol => ThinkingEffort::Off,
            ModelRole::Plan | ModelRole::Advisor => ThinkingEffort::High,
            _ => cfg.default_effort,
        };
        ResolvedRoleTarget {
            role,
            provider_id: cfg.default_provider.clone(),
            model_id: cfg.default_model.clone(),
            effort,
            max_output_tokens: cfg.max_output_tokens,
        }
    }
}
