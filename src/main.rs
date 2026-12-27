#[tokio::main]
async fn main() {
    // Единственный аргумент — путь к конфигу.
    let path = std::env::args_os().nth(1).unwrap_or_else(|| "config.toml".into());
    if let Err(e) = shio_ai::run(path.as_ref()).await {
        eprintln!("fatal: {e}");
        std::process::exit(1);
    }
}
