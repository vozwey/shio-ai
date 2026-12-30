//! Настройки из .env / окружения. Имена и дефолты совпадают с Python-версией
//! (pydantic-settings), плюс опциональный Turso Cloud.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum ContextScope {
    Chat,
    Global,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub telegram_bot_token: String,

    pub openai_api_key: String,
    pub openai_base_url: String,
    pub openai_model: String,
    pub openai_temperature: f64,
    pub openai_max_tokens: u64,
    pub openai_reasoning_effort: Option<String>,
    /// Пустая строка в .env — без переопределения User-Agent.
    pub openai_user_agent: Option<String>,

    /// Локальный файл Turso (TURSO_DB_PATH; иначе MEMORY_DB_PATH, как в Python).
    pub turso_db_path: String,
    /// Turso Cloud: если задан URL (и токен) — синхронизация с облаком,
    /// локальный файл остаётся рабочей копией.
    pub turso_database_url: Option<String>,
    pub turso_auth_token: Option<String>,

    pub log_level: String,

    pub context_size: usize,
    pub context_scope: ContextScope,
    pub snippet_context_chars: usize,
    pub search_max_results: usize,

    pub answer_max_char: usize,
    pub tool_result_max_char: usize,
    pub tool_max_iterations: usize,
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

fn missing(names: &[&str]) -> BoxError {
    format!("не заданы обязательные переменные окружения: {}", names.join(", ")).into()
}

fn parse<T>(vars: &HashMap<String, String>, name: &str, default: T, range: fn(&T) -> bool) -> Result<T, BoxError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let raw = vars.get(name);
    let value: T = match raw {
        None => default,
        Some(raw) => raw.parse().map_err(|e| format!("{name}={raw:?}: {e}"))?,
    };
    if !range(&value) {
        return Err(format!("{name}: значение вне допустимого диапазона").into());
    }
    Ok(value)
}

impl Config {
    pub fn from_vars(vars: &HashMap<String, String>) -> Result<Config, BoxError> {
        let required = ["TELEGRAM_BOT_TOKEN", "OPENAI_API_KEY", "OPENAI_BASE_URL"];
        let absent: Vec<&str> = required
            .iter()
            .filter(|name| vars.get(**name).is_none_or(|v| v.is_empty()))
            .copied()
            .collect();
        if !absent.is_empty() {
            return Err(missing(&absent));
        }
        let get = |name: &str| vars.get(name).cloned();

        let context_scope = match get("CONTEXT_SCOPE").as_deref().unwrap_or("chat") {
            "chat" => ContextScope::Chat,
            "global" => ContextScope::Global,
            other => return Err(format!("CONTEXT_SCOPE={other:?}: ожидается chat или global").into()),
        };

        let non_empty = |name: &str| get(name).filter(|v| !v.is_empty());

        Ok(Config {
            telegram_bot_token: get("TELEGRAM_BOT_TOKEN").unwrap_or_default(),
            openai_api_key: get("OPENAI_API_KEY").unwrap_or_default(),
            openai_base_url: get("OPENAI_BASE_URL").unwrap_or_default(),
            openai_model: get("OPENAI_MODEL").unwrap_or_else(|| "gpt-4o-mini".into()),
            openai_temperature: parse(vars, "OPENAI_TEMPERATURE", 0.7, |v| (0.0..=2.0).contains(v))?,
            openai_max_tokens: parse(vars, "OPENAI_MAX_TOKENS", 1500, |v| *v >= 1)?,
            openai_reasoning_effort: non_empty("OPENAI_REASONING_EFFORT"),
            openai_user_agent: match get("OPENAI_USER_AGENT") {
                None => Some("claude-cli/2.0.0 (external, cli)".into()),
                Some(_) => non_empty("OPENAI_USER_AGENT"),
            },
            turso_db_path: get("TURSO_DB_PATH")
                .or_else(|| get("MEMORY_DB_PATH"))
                .unwrap_or_else(|| "memory.db".into()),
            turso_database_url: non_empty("TURSO_DATABASE_URL"),
            turso_auth_token: non_empty("TURSO_AUTH_TOKEN"),
            log_level: get("LOG_LEVEL").unwrap_or_else(|| "INFO".into()),
            context_size: parse(vars, "CONTEXT_SIZE", 20, |v| *v >= 1)?,
            context_scope,
            snippet_context_chars: parse(vars, "SNIPPET_CONTEXT_CHARS", 25, |v| *v >= 1)?,
            search_max_results: parse(vars, "SEARCH_MAX_RESULTS", 20, |v| *v >= 1)?,
            answer_max_char: parse(vars, "ANSWER_MAX_CHAR", 4000, |v| *v >= 1)?,
            tool_result_max_char: parse(vars, "TOOL_RESULT_MAX_CHAR", 2000, |v| *v >= 1)?,
            tool_max_iterations: parse(vars, "TOOL_MAX_ITERATIONS", 5, |v| *v >= 1)?,
        })
    }

    pub fn from_env() -> Result<Config, BoxError> {
        let env_path = std::env::current_exe()?.with_file_name(".env");
        let beside_bin = env_path.try_exists()?;
        if beside_bin {
            dotenvy::from_path(&env_path).map_err(|_| format!("Не удалось прочитать {}", env_path.display()))?;
        } else if let Err(e) = dotenvy::dotenv() {
            if !e.not_found() {
                return Err("Не удалось прочитать .env".into());
            }
        }
        let mut config = Config::from_vars(&std::env::vars().collect())?;
        if beside_bin && config.turso_db_path != ":memory:" {
            config.turso_db_path = env_path.parent().unwrap().join(&config.turso_db_path)
                .to_string_lossy().into_owned();
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        let mut base: HashMap<String, String> = [
            ("TELEGRAM_BOT_TOKEN", "123:TEST"),
            ("OPENAI_API_KEY", "test-key"),
            ("OPENAI_BASE_URL", "http://127.0.0.1:9/v1"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        for (k, v) in pairs {
            base.insert(k.to_string(), v.to_string());
        }
        base
    }

    #[test]
    fn defaults_match_python_version() {
        let c = Config::from_vars(&vars(&[])).unwrap();
        assert_eq!(c.openai_model, "gpt-4o-mini");
        assert_eq!(c.openai_temperature, 0.7);
        assert_eq!(c.openai_max_tokens, 1500);
        assert_eq!(c.openai_reasoning_effort, None);
        assert_eq!(c.openai_user_agent.as_deref(), Some("claude-cli/2.0.0 (external, cli)"));
        assert_eq!(c.turso_db_path, "memory.db");
        assert_eq!(c.context_size, 20);
        assert_eq!(c.context_scope, ContextScope::Chat);
        assert_eq!(c.answer_max_char, 4000);
        assert_eq!(c.tool_result_max_char, 2000);
        assert_eq!(c.tool_max_iterations, 5);
        assert_eq!(c.snippet_context_chars, 25);
        assert_eq!(c.search_max_results, 20);
    }

    #[test]
    fn missing_required_is_an_error() {
        let err = Config::from_vars(&HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("TELEGRAM_BOT_TOKEN"), "{err}");
    }

    #[test]
    fn empty_reasoning_effort_and_user_agent_become_none() {
        let c = Config::from_vars(&vars(&[
            ("OPENAI_REASONING_EFFORT", ""),
            ("OPENAI_USER_AGENT", ""),
        ]))
        .unwrap();
        assert_eq!(c.openai_reasoning_effort, None);
        assert_eq!(c.openai_user_agent, None);
    }

    #[test]
    fn memory_db_path_is_turso_fallback_and_turso_db_path_wins() {
        let c = Config::from_vars(&vars(&[("MEMORY_DB_PATH", "porno.db")])).unwrap();
        assert_eq!(c.turso_db_path, "porno.db");
        let c = Config::from_vars(&vars(&[
            ("MEMORY_DB_PATH", "porno.db"),
            ("TURSO_DB_PATH", "fresh.db"),
        ]))
        .unwrap();
        assert_eq!(c.turso_db_path, "fresh.db");
    }

    #[test]
    fn out_of_range_and_bad_scope_are_rejected() {
        assert!(Config::from_vars(&vars(&[("OPENAI_TEMPERATURE", "3.0")])).is_err());
        assert!(Config::from_vars(&vars(&[("CONTEXT_SIZE", "0")])).is_err());
        assert!(Config::from_vars(&vars(&[("CONTEXT_SCOPE", "everywhere")])).is_err());
        assert!(Config::from_vars(&vars(&[("TOOL_MAX_ITERATIONS", "abc")])).is_err());
    }
}
