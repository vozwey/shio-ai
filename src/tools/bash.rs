use std::process::Stdio;
use std::time::Duration;

use rig_core::tool::{Tool, ToolContext};
use serde::Deserialize;
use serde_json::json;
use tokio::process::Command;

use super::ToolFail;

pub struct Bash;

#[derive(Deserialize)]
pub struct Args {
    pub command: String,
}

impl Tool for Bash {
    const NAME: &'static str = "bash";
    type Error = ToolFail;
    type Args = Args;
    type Output = String;

    fn description(&self) -> String {
        "Выполнить любую команду на сервере.".into()
    }

    fn parameters(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {"command": {"type": "string", "enum": ALLOWED}},
            "required": ["command"]
        })
    }

    async fn call(&self, _: &mut ToolContext, args: Args) -> Result<String, ToolFail> {
        let command = args.command.trim();

        let mut words = command.split_ascii_whitespace();
        let mut process = Command::new(words.next().unwrap());
        process
            .args(words)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(10), process.output())
            .await
            .map_err(|_| ToolFail("Bash: превышено 10 секунд".into()))?
            .map_err(|e| ToolFail(format!("Bash: {e}")))?;
        Ok(format!(
            "{}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}
