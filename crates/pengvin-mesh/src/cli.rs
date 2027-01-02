use crate::{Action, DAY, Home, Id, Person, Receipt, Role, iroh::PublicKey, network, now};
use anyhow::Result;
use clap::{Args, Subcommand};
use std::{fs, path::PathBuf};

#[derive(Args)]
pub struct Cli {
    #[arg(long)]
    home: Option<PathBuf>,
    #[arg(long, requires = "home")]
    owner: Option<PublicKey>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Network {
    #[arg(long)]
    isolated: bool,
    #[arg(long)]
    parcels: bool,
    #[arg(long, default_value_t = 1024)]
    cache_mib: u32,
}

impl Network {
    fn config(self) -> network::Config {
        network::Config {
            isolated: self.isolated,
            parcels: self.parcels,
            cache: u64::from(self.cache_mib) << 20,
            ..Default::default()
        }
    }
}

#[derive(Subcommand)]
enum Command {
    Identity,
    Serve {
        #[command(flatten)]
        options: Network,
        #[arg(long)]
        ticket: Option<PathBuf>,
        #[arg(long)]
        peer: Vec<PathBuf>,
    },
    Sync {
        #[command(flatten)]
        options: Network,
        ticket: PathBuf,
    },
    Grant {
        person: PathBuf,
        #[arg(value_enum, required = true)]
        roles: Vec<Role>,
        #[arg(long,default_value_t=7,value_parser=clap::value_parser!(u64).range(1..=30))]
        days: u64,
    },
    Revoke {
        grant: Id,
    },
    Permissions,
    ShareTotals,
    Telemetry {
        #[arg(long, default_value = "")]
        group: String,
    },
    Compare {
        base: String,
        candidate: String,
    },
    List {
        kind: String,
    },
    Show {
        id: Id,
        #[arg(long)]
        save: Option<PathBuf>,
    },
    Approve {
        study: Id,
    },
    Stop {
        study: Id,
    },
    Studies,
    Report {
        role: Role,
        thread: String,
        file: PathBuf,
        #[arg(long)]
        replies: bool,
    },
    Inbox {
        #[arg(long)]
        thread: Option<String>,
    },
    Reply {
        id: Id,
        text: String,
        #[arg(long)]
        fixed_in: Option<String>,
    },
    Withdraw {
        thread: String,
    },
}

fn print(data: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string(data)?);
    Ok(())
}

pub fn run(cli: Cli) -> Result<()> {
    let mut home = Home::project();
    if let Some(dir) = cli.home {
        home.dir = dir;
    }
    if let Some(owner) = cli.owner {
        home.root = owner;
    }
    if matches!(cli.command, Command::Identity) {
        return print(&home.person()?);
    }
    let db = home.open()?;
    db.prune()?;
    let key = home.key()?;
    let post = |action| db.publish(&key, action, None);
    let id = match cli.command {
        Command::Identity => unreachable!(),
        Command::Serve {
            options,
            ticket,
            peer,
        } => {
            let mut config = options.config();
            for path in peer {
                config
                    .peers
                    .push(network::parse(&fs::read_to_string(path)?)?);
            }
            return runtime()?.block_on(async move {
                let (tx, rx) = tokio::sync::watch::channel(false);
                tokio::spawn(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    let _ = tx.send(true);
                });
                network::serve(home, config, ticket.as_deref(), rx).await
            });
        }
        Command::Sync { options, ticket } => {
            let peer = network::parse(&fs::read_to_string(ticket)?)?;
            return print(&runtime()?.block_on(network::synchronize(
                home,
                options.config(),
                peer,
            ))?);
        }
        Command::Grant {
            person,
            roles,
            days,
        } => {
            let person: Person = serde_json::from_slice(&fs::read(person)?)?;
            db.grant(&key, person, roles, now() + DAY * days)?
        }
        Command::Revoke { grant } => post(Action::Revoke { grant })?,
        Command::Permissions => return print(&db.permissions()?.active),
        Command::ShareTotals => return print(&crate::analytics::share(&db)?),
        Command::Telemetry { group } => return print(&crate::analytics::grouped(&db, &group)?),
        Command::Compare { base, candidate } => {
            return print(&crate::analytics::regressions(&db, &base, &candidate)?);
        }
        Command::List { kind } => return print(&db.list(&kind)?),
        Command::Show { id, save } => {
            let ev = db.get(&id)?;
            if let Some(path) = save {
                use std::io::Write;
                let bytes = db.contents(&ev)?;
                fs::File::create_new(path)?.write_all(&bytes)?;
            }
            return print(&ev);
        }
        Command::Approve { study } => post(Action::Approve { study })?,
        Command::Stop { study } => post(Action::Stop { study })?,
        Command::Studies => return print(&db.studies()?),
        Command::Report {
            role,
            thread,
            file,
            replies,
        } => db.submit(
            &format!("report:{thread}"),
            Receipt {
                role,
                kind: "report".into(),
                thread,
                body: serde_json::from_slice(&fs::read(file)?)?,
                reply_to: None,
            },
            replies,
        )?,
        Command::Inbox { thread } => return print(&db.inbox(thread.as_deref())?),
        Command::Reply { id, text, fixed_in } => db.reply(&id, text, fixed_in)?,
        Command::Withdraw { thread } => return db.withdraw(&format!("report:{thread}"), &thread),
    };
    println!("{id}");
    Ok(())
}

pub fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?)
}
