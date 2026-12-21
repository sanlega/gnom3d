//! gnom3d-mcp — run the GNOM3D MCP server headless (stdio by default, or Streamable HTTP).

use gnom3d_mcp::{Config, Server, Session, http, run_stdio};
use std::path::PathBuf;

const USAGE: &str = "gnom3d-mcp [--root DIR] [--project FILE.g3d] [--read-only] [--http 127.0.0.1:7431] [--token TOKEN]

  --root       directory the server may read/write (default: current directory)
  --project    project to open at start (default: a new empty project)
  --read-only  refuse every modifying tool
  --http       serve Streamable HTTP at ADDR/mcp instead of stdio
  --token      bearer token required for HTTP (mandatory for non-loopback addresses)";

fn main() {
    // Report text (checks, rider, dossier) follows the user's language, like the desktop app.
    gnom3d_i18n::init();
    if let Err(e) = run() {
        eprintln!("gnom3d-mcp: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let root = flag("--root").map(PathBuf::from).unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?);
    let session = match flag("--project") {
        Some(p) => Session::open(&root.join(p))?,
        None => Session::new(gnom3d_i18n::t!("Untitled show"), Default::default()),
    };
    let mut server = Server::new(Config { root, read_only: args.iter().any(|a| a == "--read-only") }, session);
    match flag("--http") {
        None => run_stdio(&mut server).map_err(|e| e.to_string()),
        Some(addr) => {
            let h = http::start(&addr, flag("--token"), || {})?;
            eprintln!("gnom3d-mcp listening on http://{}/mcp", h.addr);
            for req in h.requests {
                let _ = req.reply.send(server.handle_text(&req.body));
            }
            Ok(())
        }
    }
}
