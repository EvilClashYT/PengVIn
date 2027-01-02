use clap::Parser;

#[derive(Parser)]
struct Args {
    #[command(flatten)]
    cli: pengvin_mesh::cli::Cli,
}

fn main() -> anyhow::Result<()> {
    pengvin_mesh::cli::run(Args::parse().cli)
}
