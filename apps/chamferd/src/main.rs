//! `chamferd` — headless Chamfer daemon: engine + HTTP/WebSocket/MCP server +
//! durable render jobs in SQLite. Also runs the MCP stdio transport.

use chamfer_agent::{ActorConfig, McpServer};
use chamfer_server::{serve_listener, AppState, OpenProjectOptions};
use chamfer_time::FrameRate;
use clap::Parser;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

/// Chamfer headless agent daemon.
#[derive(Debug, Parser)]
#[command(
    name = "chamferd",
    version,
    about = "Chamfer headless daemon: HTTP, WebSocket, MCP, and durable render jobs"
)]
struct Args {
    /// Project bundle path to open or create.
    #[arg(long)]
    project: Option<PathBuf>,
    /// Loopback bind address for the HTTP server.
    #[arg(long, default_value = "127.0.0.1")]
    bind: String,
    /// TCP port for the HTTP server (0 picks a free port).
    #[arg(long, default_value_t = 8787)]
    port: u16,
    /// Actor spec `name:mode:token[:allowlist1;allowlist2]`. Repeatable.
    #[arg(long = "actor")]
    actors: Vec<String>,
    /// Create the project when it does not exist yet.
    #[arg(long)]
    create: bool,
    /// Project name when creating.
    #[arg(long, default_value = "Chamfer Project")]
    name: String,
    /// Project width when creating.
    #[arg(long, default_value_t = 1920)]
    width: u32,
    /// Project height when creating.
    #[arg(long, default_value_t = 1080)]
    height: u32,
    /// Project frame rate when creating (`30`, `29.97`, `30000/1001`).
    #[arg(long, default_value = "30")]
    fps: String,
    /// Run the MCP stdio transport instead of the HTTP server.
    #[arg(long)]
    mcp_stdio: bool,
    /// Run the reproducible M4 gate demo (rushes + brief + music -> vertical
    /// cut + three variants) in this output folder, then exit.
    #[arg(long)]
    gate_demo: Option<PathBuf>,
    /// Resolution scale for --gate-demo (1.0 = 1080x1920).
    #[arg(long, default_value_t = 0.2)]
    gate_scale: f64,
    /// Cut duration in seconds for --gate-demo.
    #[arg(long, default_value_t = 60)]
    gate_duration: i64,
    /// Output frame rate for --gate-demo.
    #[arg(long, default_value_t = 5)]
    gate_fps: u32,
}

fn parse_actors(args: &Args) -> Result<Vec<ActorConfig>, String> {
    let mut specs = args.actors.clone();
    if specs.is_empty() {
        if args.mcp_stdio {
            specs.push("mcp-client:autopilot:stdio".to_owned());
        } else {
            return Err(
                "at least one --actor name:mode:token[:allowlist] is required for the HTTP server"
                    .to_owned(),
            );
        }
    }
    specs
        .iter()
        .map(|spec| ActorConfig::from_spec(spec))
        .collect()
}

async fn run(args: Args) -> Result<(), String> {
    if let Some(root) = args.gate_demo.clone() {
        let options = chamfer_agent::demo::GateDemoOptions {
            root,
            scale: args.gate_scale,
            duration_secs: args.gate_duration,
            fps: args.gate_fps,
        };
        let report = chamfer_agent::demo::run_m4_gate_demo(&options)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
        );
        return Ok(());
    }
    let actors = parse_actors(&args)?;
    let frame_rate = args
        .fps
        .parse::<FrameRate>()
        .map_err(|err| format!("invalid --fps '{}': {err}", args.fps))?;
    let state = AppState::new(actors.clone());

    if args.mcp_stdio {
        let project = args
            .project
            .clone()
            .ok_or_else(|| "--mcp-stdio requires --project".to_owned())?;
        let options = OpenProjectOptions {
            path: project,
            name: args.name.clone(),
            width: args.width,
            height: args.height,
            frame_rate,
            create: args.create,
        };
        let (session, _created) = state
            .open_session(&options)
            .map_err(|err| err.to_string())?;
        let actor = actors
            .first()
            .cloned()
            .ok_or_else(|| "MCP stdio needs an actor".to_owned())?;
        let server = McpServer::new(session, actor);
        chamfer_agent::mcp::run_stdio(&server).map_err(|err| format!("stdio failed: {err}"))?;
        return Ok(());
    }

    if let Some(project) = args.project.clone() {
        let options = OpenProjectOptions {
            path: project,
            name: args.name.clone(),
            width: args.width,
            height: args.height,
            frame_rate,
            create: args.create,
        };
        let (session, created) = state
            .open_session(&options)
            .map_err(|err| err.to_string())?;
        eprintln!(
            "chamferd project {} ({}) {} at {}",
            session.id,
            if created { "created" } else { "opened" },
            session.revision(),
            session.path.display()
        );
    }

    let addr: SocketAddr = format!("{}:{}", args.bind, args.port)
        .parse()
        .map_err(|err| format!("invalid bind address '{}:{}': {err}", args.bind, args.port))?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|err| format!("cannot bind {addr}: {err}"))?;
    let local = listener
        .local_addr()
        .map_err(|err| format!("cannot read local address: {err}"))?;
    println!("chamferd listening on http://{local}");
    let _ = std::io::stdout().flush();
    serve_listener(listener, state)
        .await
        .map_err(|err| err.to_string())
}

fn main() -> ExitCode {
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(err) => {
            let _ = err.print();
            return if err.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        eprintln!("chamferd: cannot start async runtime");
        return ExitCode::FAILURE;
    };
    match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("chamferd: {err}");
            ExitCode::FAILURE
        }
    }
}
