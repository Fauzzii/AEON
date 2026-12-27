use std::env;

use aeon_server::auth::sha256_hex;
use aeon_server::connect_and_migrate;
use aeon_server::error::ServerError;
use clap::{Parser, Subcommand};
use uuid::Uuid;

#[derive(Debug, Parser)]
#[command(name = "aeon", version, about = "Operator CLI for AEON")]
struct Cli {
    /// PostgreSQL connection URL (falls back to DATABASE_URL env var)
    #[arg(long, global = true)]
    database_url: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Manage projects and API tokens
    Project {
        #[command(subcommand)]
        action: ProjectCommands,
    },
    /// Check PostgreSQL connectivity and print database counts
    Status,
}

#[derive(Debug, Subcommand)]
enum ProjectCommands {
    /// Create a new project and generate a one-time API bearer token
    Create {
        /// Human-readable project name
        #[arg(long)]
        name: String,

        /// Optional custom project_id (auto-generated if omitted)
        #[arg(long)]
        id: Option<String>,
    },
    /// List all registered projects
    List,
}

fn resolve_database_url(flag: Option<String>) -> Result<String, ServerError> {
    if let Some(url) = flag.filter(|s| !s.trim().is_empty()) {
        return Ok(url);
    }
    env::var("DATABASE_URL").map_err(|_| {
        ServerError::Config("DATABASE_URL must be set or passed via --database-url".to_owned())
    })
}

fn generate_api_token() -> String {
    format!(
        "aeon_{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )
}

#[tokio::main]
async fn main() -> Result<(), ServerError> {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();
    let db_url = resolve_database_url(cli.database_url)?;
    let pool = connect_and_migrate(&db_url).await?;

    match cli.command {
        Commands::Project {
            action: ProjectCommands::Create { name, id },
        } => {
            let project_id = id.unwrap_or_else(|| format!("proj_{}", Uuid::now_v7()));
            let raw_token = generate_api_token();
            let token_hash = sha256_hex(raw_token.as_bytes());

            sqlx::query(
                "INSERT INTO projects (project_id, name, api_token_hash) VALUES ($1, $2, $3)",
            )
            .bind(&project_id)
            .bind(name.trim())
            .bind(&token_hash)
            .execute(&pool)
            .await?;

            println!("Project created successfully.");
            println!("  project_id : {project_id}");
            println!("  name       : {}", name.trim());
            println!("  api_token  : {raw_token}");
            println!("\nSave this api_token now; only its SHA-256 hash is stored in PostgreSQL.");
        }
        Commands::Project {
            action: ProjectCommands::List,
        } => {
            let rows: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT project_id, name, created_at::TEXT FROM projects ORDER BY created_at ASC",
            )
            .fetch_all(&pool)
            .await?;

            if rows.is_empty() {
                println!("No projects registered yet.");
            } else {
                println!("{:<44}  {:<24}  CREATED_AT", "PROJECT_ID", "NAME");
                for (pid, name, created_at) in rows {
                    println!("{pid:<44}  {name:<24}  {created_at}");
                }
            }
        }
        Commands::Status => {
            let (projects, devices, records, changes): (i64, i64, i64, i64) = sqlx::query_as(
                "SELECT
                    (SELECT COUNT(*) FROM projects),
                    (SELECT COUNT(*) FROM devices),
                    (SELECT COUNT(*) FROM server_records),
                    (SELECT COUNT(*) FROM change_log)",
            )
            .fetch_one(&pool)
            .await?;

            println!("AEON PostgreSQL status: healthy");
            println!("  projects   : {projects}");
            println!("  devices    : {devices}");
            println!("  records    : {records}");
            println!("  change_log : {changes}");
        }
    }

    Ok(())
}
