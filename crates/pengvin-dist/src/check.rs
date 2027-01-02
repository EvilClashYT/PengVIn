use crate::{
    dht, git,
    manifest::{Channel, MAINTAINER_PUBLIC_KEY},
    paths,
};
use anyhow::{Context, Result, bail};

pub fn watch(
    unstable: bool,
    continuous: bool,
    ended: impl Fn() -> bool,
    mut update: impl FnMut(&[u8]),
) -> Result<Vec<u8>> {
    let key = &MAINTAINER_PUBLIC_KEY;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let mut sources = dht::Sources { public: true, ..Default::default() };
        let config = dht::DhtConfig::default();
        let channel = if unstable { Channel::Unstable } else { Channel::Main };
        let mut last = None;
        let mut checks = tokio::time::interval(std::time::Duration::from_secs(15 * 60));
        checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut first = true;
        let mut cancel = tokio::time::interval(std::time::Duration::from_millis(500));
        let monitor = async {
            loop {
                checks.tick().await;
                let cached = dht::known(key)?;
                let result = dht::discover(key, cached.as_ref(), &config, &sources, false, |release| {
                    dht::remember(&release.record)?;
                    if last.as_ref().is_none_or(|(seq, _)| *seq < release.record.seq) {
                        let reply = describe(release, channel, true)?;
                        update(&reply);
                        last = Some((release.record.seq, reply));
                    }
                    Ok(())
                })
                .await?;
                if !result.confirmed_live {
                    bail!("Could not check for updates. Check your connection and try again.");
                }
                if !continuous {
                    return last
                        .map(|(_, bytes)| bytes)
                        .context("No release is available for this channel.");
                }
                sources.network = result.discovery;
                if first {
                    checks.reset_after(std::time::Duration::from_secs(60));
                    first = false;
                }
            }
        };
        tokio::select! {
            response = monitor => response,
            _ = async { while !ended() { cancel.tick().await; } } => bail!("Update check cancelled."),
        }
    });
    runtime.shutdown_background();
    result
}

pub(crate) fn describe(
    release: &dht::ResolvedRelease,
    channel: Channel,
    history: bool,
) -> Result<Vec<u8>> {
    use std::io::Write;
    let tip = release
        .manifest
        .commit_for(channel)
        .context("No release is available for this channel.")?;
    let mut out = Vec::new();
    writeln!(out, "{tip}")?;
    if history {
        let store = paths::store_dir();
        let current = git::rev_parse_branch(&store, channel.branch_name());
        let available = git::has_commit(&store, tip);
        if available
            && let Some(current) = &current
            && !git::is_ancestor(&store, current, tip)
        {
            bail!("This release does not follow your last verified update.");
        }
        if !available && let Some(notes) = &release.manifest.notes {
            let note = &notes[usize::from(channel == Channel::Unstable)];
            write!(out, "{tip}\t\t\t{}\0", note.replace('\0', ""))?;
        }
        let local = if available {
            Some(tip)
        } else {
            current.as_deref()
        };
        if let Some(local) = local {
            let log = git::git_output(
                &store,
                &[
                    "log",
                    "-z",
                    "--first-parent",
                    "--no-show-signature",
                    "--format=%H%x09%cs%x09%s%x09%B",
                    local,
                    "--",
                ],
            )?;
            out.write_all(log.as_bytes())?;
        }
    }
    Ok(out)
}
