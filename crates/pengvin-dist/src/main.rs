use clap::Parser;

#[derive(Parser)]
#[command(name = "pengvin-dist", about = "Manage PengVIn releases.")]
struct App {
    #[command(flatten)]
    dist: pengvin_dist::cli::Cli,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Accept both `pengvin-dist sync ...` and `pengvin-dist dist sync ...` uniformly.
    let parsed = if args.get(1).is_some_and(|a| a == "dist") {
        let mut trimmed = Vec::with_capacity(args.len() - 1);
        trimmed.push(args[0].clone());
        trimmed.extend_from_slice(&args[2..]);
        App::parse_from(trimmed)
    } else {
        App::parse_from(args)
    };
    if let Err(err) = pengvin_dist::cli::run(parsed.dist) {
        eprintln!("{err:#}");
        std::process::exit(20);
    }
}
