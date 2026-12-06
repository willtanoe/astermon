//! `astermon-node` CLI entrypoint.

use std::path::PathBuf;

use astermon_node::{
    client::{enroll_with_fingerprint, run_daemon},
    state::NodeStateStore,
};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "astermon-node",
    version,
    about = "Astermon typed-tool node agent"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Enroll this node with the hub using a one-time enrollment token.
    Enroll {
        #[arg(long)]
        hub_url: String,
        #[arg(long, env = "ASTERMON_ENROLL_TOKEN")]
        token: Option<String>,
        #[arg(long)]
        token_file: Option<PathBuf>,
        #[arg(long, default_value = "/var/lib/astermon-node")]
        state_dir: PathBuf,
        #[arg(long)]
        hub_fingerprint: Option<String>,
    },
    /// Run the outbound-only WSS node daemon.
    Run {
        #[arg(long, default_value = "/var/lib/astermon-node")]
        state_dir: PathBuf,
        #[arg(long, default_value = "/etc/astermon-node/policy.toml")]
        policy: PathBuf,
    },
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Enroll {
            hub_url,
            token,
            token_file,
            state_dir,
            hub_fingerprint,
        } => {
            let tok = if let Some(path) = token_file {
                match std::fs::read_to_string(&path) {
                    Ok(s) => s.trim().to_string(),
                    Err(e) => {
                        eprintln!("failed to read token file {}: {e}", path.display());
                        std::process::exit(1);
                    }
                }
            } else if let Some(t) = token {
                t
            } else {
                eprintln!("either --token, --token-file, or ASTERMON_ENROLL_TOKEN is required");
                std::process::exit(1);
            };
            let store = NodeStateStore::new(state_dir);
            match enroll_with_fingerprint(&hub_url, &tok, hub_fingerprint.as_deref(), &store).await
            {
                Ok(id) => {
                    println!("enrolled node_id={} label={}", id.node_id, id.label);
                }
                Err(e) => {
                    eprintln!("enrollment failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::Run { state_dir, policy } => {
            let store = NodeStateStore::new(state_dir);
            if let Err(e) = run_daemon(&store, &policy).await {
                eprintln!("astermon-node stopped: {e}");
                std::process::exit(1);
            }
        }
    }
}
