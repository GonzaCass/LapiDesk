use lapidesk_protocol::DEFAULT_RELAY_PORT;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let mut bind_addr = format!("0.0.0.0:{}", DEFAULT_RELAY_PORT);
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--bind" | "-b" => {
                if let Some(val) = args.get(i + 1) {
                    bind_addr = val.clone();
                    i += 1;
                }
            }
            "--help" | "-h" => {
                println!("LapiDesk Relay Server");
                println!("Uso: lapidesk-relay [--bind 0.0.0.0:7878]");
                return Ok(());
            }
            _ => {}
        }
        i += 1;
    }

    let listener = TcpListener::bind(&bind_addr).await?;
    lapidesk_relay::run_relay(listener, None).await?;
    Ok(())
}
