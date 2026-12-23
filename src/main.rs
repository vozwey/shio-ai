#[tokio::main]
async fn main() {
    if let Err(e) = shio_ai::run().await {
        eprintln!("fatal: {e}");
        std::process::exit(1);
    }
}
