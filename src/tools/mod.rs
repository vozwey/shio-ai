//! Тулы: определения для модели (Rig Tool) и диспетчер вызовов.
//!
//! Диспетчер вызывается из ручного тул-лупа в llm.rs. Обёртка там же
//! (аналог ToolGuard в Python): лог, обрезка результата, ошибка — строкой
//! модели вместо падения.

mod bash;
pub mod guard;
pub mod memory;
pub mod web;

use std::fmt;
use std::sync::Arc;

use rig_core::completion::ToolDefinition;
use rig_core::tool::{Tool, ToolContext, tool_definition};

use crate::deps::Deps;

use memory::{
    AddMemory, DeleteMemory, GetMemoryByTag, ListMemory, ListMemoryTags, SearchMemory,
};
use web::{FetchUrl, SearchWeb};

/// Имена тулов в порядке, как в Python (TOOLS): попадают в системный промпт.
pub const TOOL_NAMES: [&str; 9] = [
    "bash",
    "search_web",
    "fetch_url",
    "add_memory",
    "search_memory",
    "list_memory_tags",
    "get_memory_by_tag",
    "list_memory",
    "delete_memory",
];

#[derive(Debug)]
pub struct ToolFail(pub String);

impl fmt::Display for ToolFail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ToolFail {}

fn fail<T>(message: impl Into<String>) -> Result<T, String> {
    Err(message.into())
}

pub struct Tools {
    deps: Arc<Deps>,
    http: reqwest::Client,
}

impl Tools {
    pub fn new(deps: Arc<Deps>, http: reqwest::Client) -> Self {
        Self { deps, http }
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        vec![
            tool_definition(&bash::Bash),
            tool_definition(&SearchWeb { http: self.http.clone() }),
            tool_definition(&FetchUrl { http: self.http.clone() }),
            tool_definition(&AddMemory { deps: self.deps.clone() }),
            tool_definition(&SearchMemory { deps: self.deps.clone() }),
            tool_definition(&ListMemoryTags { deps: self.deps.clone() }),
            tool_definition(&GetMemoryByTag { deps: self.deps.clone() }),
            tool_definition(&ListMemory { deps: self.deps.clone() }),
            tool_definition(&DeleteMemory { deps: self.deps.clone() }),
        ]
    }

    /// Выполнить один вызов. Ошибка возвращается строкой — её превратит
    /// обёртка в llm.rs в «Ошибка тула: ...» для модели.
    pub async fn execute(
        &self,
        name: &str,
        arguments: &serde_json::Map<String, serde_json::Value>,
        invalid_arguments: Option<&str>,
    ) -> Result<String, String> {
        if let Some(raw) = invalid_arguments {
            return fail(format!("failed to parse tool arguments: {raw}"));
        }
        if name == "fetch_url" {
            let url = arguments.get("url").and_then(|v| v.as_str()).unwrap_or_default();
            if let Err(reason) = guard::check_url(url) {
                return Ok(format!("Запрещённый URL: {reason}"));
            }
        }
        let value = serde_json::Value::Object(arguments.clone());
        let mut ctx = ToolContext::new();

        macro_rules! run {
            ($tool:expr, $args_ty:ty) => {{
                let args: $args_ty = serde_json::from_value(value).map_err(|e| e.to_string())?;
                $tool.call(&mut ctx, args).await.map_err(|e| e.to_string())
            }};
        }

        match name {
            "bash" => run!(bash::Bash, bash::Args),
            "search_web" => run!(SearchWeb { http: self.http.clone() }, web::SearchWebArgs),
            "fetch_url" => run!(FetchUrl { http: self.http.clone() }, web::FetchUrlArgs),
            "add_memory" => run!(AddMemory { deps: self.deps.clone() }, memory::AddMemoryArgs),
            "search_memory" => {
                run!(SearchMemory { deps: self.deps.clone() }, memory::SearchMemoryArgs)
            }
            "list_memory_tags" => {
                run!(ListMemoryTags { deps: self.deps.clone() }, memory::EmptyArgs)
            }
            "get_memory_by_tag" => {
                run!(GetMemoryByTag { deps: self.deps.clone() }, memory::GetMemoryByTagArgs)
            }
            "list_memory" => run!(ListMemory { deps: self.deps.clone() }, memory::EmptyArgs),
            "delete_memory" => {
                run!(DeleteMemory { deps: self.deps.clone() }, memory::DeleteMemoryArgs)
            }
            other => fail(format!("неизвестный инструмент: {other}")),
        }
    }
}
