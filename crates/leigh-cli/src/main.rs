use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "leighc", about = "Leigh language compiler")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Compile a .l file to WASM
    Build {
        input: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Compile and run a .l file
    Run { input: PathBuf },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Build { input, out } => {
            let src = std::fs::read_to_string(&input)
                .with_context(|| format!("reading {}", input.display()))?;
            let compiled = leighc::compile(&src).map_err(|e| anyhow::anyhow!("{e}"))?;
            let out_path = out.unwrap_or_else(|| input.with_extension("wasm"));
            std::fs::write(&out_path, &compiled.wasm)
                .with_context(|| format!("writing {}", out_path.display()))?;
            // Sidecar layouts.json for non-Rust hosts (e.g. browser).
            let layouts_path = out_path.with_extension("layouts.json");
            let json = serde_json::to_string_pretty(&compiled.layouts)?;
            std::fs::write(&layouts_path, json)
                .with_context(|| format!("writing {}", layouts_path.display()))?;
            println!("wrote {}", out_path.display());
            println!("wrote {}", layouts_path.display());
        }
        Cmd::Run { input } => {
            let src = std::fs::read_to_string(&input)
                .with_context(|| format!("reading {}", input.display()))?;
            let compiled = leighc::compile(&src).map_err(|e| anyhow::anyhow!("{e}"))?;
            let rt = leigh_runtime::Runtime::new();
            let lines = rt.run(&compiled.wasm, compiled.layouts)?;
            for l in lines {
                println!("{l}");
            }
        }
    }
    Ok(())
}
