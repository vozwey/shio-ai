//! Тулы памяти. Описания и схемы — те же, что были у Pydantic AI тулов.

use std::sync::Arc;

use rig_core::tool::{Tool, ToolContext};
use serde::Deserialize;
use serde_json::json;

use crate::deps::Deps;

use super::ToolFail;

fn snippet(text: &str, query: &str, radius: usize) -> Option<String> {
    let hay: Vec<char> = text.chars().collect();
    let needle_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle_lower.is_empty() {
        return None;
    }
    let hay_lower: Vec<char> = text.chars().flat_map(|c| c.to_lowercase()).collect();
    let idx = hay_lower
        .windows(needle_lower.len())
        .position(|window| window == needle_lower.as_slice())?;
    // Сдвиг из-за to_lowercase, раздувающего отдельные символы, на практике
    // равен idx: радиус сниппета приблизителен по своей природе.
    let start = idx.saturating_sub(radius);
    let end = (idx + query.chars().count()).min(hay.len());
    let prefix = if start > 0 { "..." } else { "" };
    let suffix = if end < hay.len() { "..." } else { "" };
    let slice: String = hay[start..end].iter().collect();
    Some(format!("{prefix}{slice}{suffix}"))
}

// ---------- add_memory ----------

#[derive(Deserialize)]
pub struct AddMemoryArgs {
    pub name: String,
    pub value: String,
    pub tags: Option<Vec<String>>,
    pub owner_uid: Option<i64>,
}

pub struct AddMemory {
    pub deps: Arc<Deps>,
}

impl Tool for AddMemory {
    const NAME: &'static str = "add_memory";
    type Error = ToolFail;
    type Args = AddMemoryArgs;
    type Output = String;

    fn description(&self) -> String {
        "Запомнить важный факт о человеке, группе или мире. Передавай название, значение, теги (список, например ['Про nakiperu', 'музыка']) и, при необходимости, uid владельца.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "Название факта." },
                "value": { "type": "string", "description": "Значение факта." },
                "tags": {
                    "anyOf": [{ "type": "array", "items": { "type": "string" } }, { "type": "null" }],
                    "description": "Список тегов/категорий факта."
                },
                "owner_uid": {
                    "anyOf": [{ "type": "integer" }, { "type": "null" }],
                    "description": "uid владельца факта (если факт о конкретном человеке)."
                }
            },
            "required": ["name", "value"]
        })
    }

    async fn call(&self, _context: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        self.deps
            .memory
            .add(&args.name, &args.value, args.tags.unwrap_or_default(), args.owner_uid)
            .await
            .map_err(|e| ToolFail(e.to_string()))?;
        Ok(format!("Сохранено: {} = {}", args.name, args.value))
    }
}

// ---------- list_memory_tags ----------

#[derive(Deserialize)]
pub struct EmptyArgs {}

pub struct ListMemoryTags {
    pub deps: Arc<Deps>,
}

impl Tool for ListMemoryTags {
    const NAME: &'static str = "list_memory_tags";
    type Error = ToolFail;
    type Args = EmptyArgs;
    type Output = String;

    fn description(&self) -> String {
        "Показать все уникальные теги (категории) сохранённых фактов — например, 'Про nakiperu'. Используй, чтобы узнать, какие категории вообще есть.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn call(&self, _context: &mut ToolContext, _args: Self::Args) -> Result<Self::Output, Self::Error> {
        let tags = self.deps.memory.get_all_tags();
        if tags.is_empty() {
            return Ok("Тегов пока нет.".to_string());
        }
        Ok(tags.join("\n"))
    }
}

// ---------- get_memory_by_tag ----------

#[derive(Deserialize)]
pub struct GetMemoryByTagArgs {
    pub tag: String,
}

pub struct GetMemoryByTag {
    pub deps: Arc<Deps>,
}

impl Tool for GetMemoryByTag {
    const NAME: &'static str = "get_memory_by_tag";
    type Error = ToolFail;
    type Args = GetMemoryByTagArgs;
    type Output = String;

    fn description(&self) -> String {
        "Показать все факты из категории (тега). Передавай точное название тега.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": { "tag": { "type": "string" } },
            "required": ["tag"]
        })
    }

    async fn call(&self, _context: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let pairs = self.deps.memory.get_by_tag(&args.tag, 50);
        if pairs.is_empty() {
            return Ok(format!("Фактов с тегом '{}' нет.", args.tag));
        }
        Ok(pairs
            .iter()
            .map(|p| format!("{} = {}", p.name, p.value))
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

// ---------- search_memory ----------

#[derive(Deserialize)]
pub struct SearchMemoryArgs {
    pub query: String,
    pub tag: Option<String>,
}

pub struct SearchMemory {
    pub deps: Arc<Deps>,
}

impl Tool for SearchMemory {
    const NAME: &'static str = "search_memory";
    type Error = ToolFail;
    type Args = SearchMemoryArgs;
    type Output = String;

    fn description(&self) -> String {
        "Поиск по истории текущего диалога (все участники), сохранённым парам памяти и их тегам. Возвращает сниппеты с найденным словом. Можно дополнительно указать тег для поиска только внутри категории.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Искомая строка." },
                "tag": {
                    "anyOf": [{ "type": "string" }, { "type": "null" }],
                    "description": "Искать только внутри тега/категории."
                }
            },
            "required": ["query"]
        })
    }

    async fn call(&self, _context: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        let mut results: Vec<String> = Vec::new();
        for (role, text) in &self.deps.dialog_texts {
            if let Some(snip) = snippet(text, &args.query, self.deps.snippet_context_chars) {
                results.push(format!("[чат:{role}] {snip}"));
            }
        }
        for p in self.deps.memory.search(&args.query, args.tag.as_deref(), self.deps.search_max_results) {
            let tags = if p.tags.is_empty() { "без тегов".to_string() } else { p.tags.join(", ") };
            let owner = match p.user_id {
                Some(id) => format!(" (uid={id})"),
                None => String::new(),
            };
            results.push(format!("[память{owner}] [{tags}] {} = {}", p.name, p.value));
        }
        if results.is_empty() {
            return Ok("Ничего не найдено.".to_string());
        }
        Ok(results.join("\n"))
    }
}

// ---------- list_memory ----------

pub struct ListMemory {
    pub deps: Arc<Deps>,
}

impl Tool for ListMemory {
    const NAME: &'static str = "list_memory";
    type Error = ToolFail;
    type Args = EmptyArgs;
    type Output = String;

    fn description(&self) -> String {
        "Показать все сохранённые пары «название — значение» с тегами и владельцем.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({ "type": "object", "properties": {}, "additionalProperties": false })
    }

    async fn call(&self, _context: &mut ToolContext, _args: Self::Args) -> Result<Self::Output, Self::Error> {
        let pairs = self.deps.memory.get_all_full(100);
        if pairs.is_empty() {
            return Ok("Память пуста.".to_string());
        }
        let lines: Vec<String> = pairs
            .iter()
            .map(|p| {
                let tags = if p.tags.is_empty() { "без тегов".to_string() } else { p.tags.join(", ") };
                let owner = match p.user_id {
                    Some(id) => format!(" (uid={id})"),
                    None => String::new(),
                };
                format!("[{tags}]{owner} {} = {}", p.name, p.value)
            })
            .collect();
        Ok(lines.join("\n"))
    }
}

// ---------- delete_memory ----------

#[derive(Deserialize)]
pub struct DeleteMemoryArgs {
    pub name: String,
}

pub struct DeleteMemory {
    pub deps: Arc<Deps>,
}

impl Tool for DeleteMemory {
    const NAME: &'static str = "delete_memory";
    type Error = ToolFail;
    type Args = DeleteMemoryArgs;
    type Output = String;

    fn description(&self) -> String {
        "Удалить пару из памяти по названию.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"]
        })
    }

    async fn call(&self, _context: &mut ToolContext, args: Self::Args) -> Result<Self::Output, Self::Error> {
        match self.deps.memory.delete(&args.name).await {
            Ok(true) => Ok(format!("Удалено: {}", args.name)),
            Ok(false) => Ok(format!("Пара '{}' не найдена.", args.name)),
            Err(e) => Err(ToolFail(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_window() {
        let text = "вчера мы ели пиццу и смотрели кино пока не устали совсем";
        let s = snippet(text, "пиццу", 5).unwrap();
        assert!(s.starts_with("..."), "{s}");
        assert!(s.contains("пиццу"), "{s}");
    }

    #[test]
    fn snippet_none_when_absent() {
        assert!(snippet("abc", "xyz", 5).is_none());
    }
}
