use super::{
    Action, App, Dashboard, Rc, Value, date, elapsed, en, fact, items, list, matches_search, model,
    post, s, text, title_case,
};
use anyhow::{Result, ensure};
use pengvin_experiments::studio::{self, Draft};
use pengvin_gui::slint::{ComponentHandle, Model};
use pengvin_gui::{ReportRow, SharedReport};
use sha2::{Digest, Sha256};

fn kind(tag: &str) -> &'static str {
    match tag {
        "performance" => en("Performance"),
        "stability" => en("Stability"),
        "crash" => en("Crash"),
        _ => en("Problem report"),
    }
}

fn row(item: &Value) -> ReportRow {
    let tag = text(&item["kind"]);
    let version = text(&item["version"]);
    let title = kind(tag);
    let gpu = text(&item["gpu"]);
    let value = if let Some(fps) = item["fps"].as_f64() {
        format!("{fps:.1} fps")
    } else {
        title_case(text(&item["outcome"]).replace('_', " "))
    };
    let signature = text(&item["signature"]);
    let category = text(&item["category"]);
    ReportRow {
        key: s(text(&item["id"])),
        kind: s(title),
        date: s(date(item["time"].as_u64(), false)),
        gpu: s(gpu),
        version: s(version.chars().take(8).collect::<String>()),
        search: s(format!("{title} {gpu} {version} {value} {signature} {category}").to_lowercase()),
        value: s(value),
    }
}

pub(super) fn detail(id: String, report: &Value) -> SharedReport {
    let data = &report["data"];
    let config = if data["configuration"].is_object() {
        &data["configuration"]
    } else {
        &data["environment"]
    };
    let mut facts = Vec::new();
    for (name, key) in [
        (en("Version"), "revision"),
        (en("GPU"), "gpu"),
        (en("Driver"), "driver"),
        (en("CPU"), "cpu"),
    ] {
        if let Some(value) = config[key].as_str().or_else(|| data[key].as_str()) {
            facts.push(fact(name, value.chars().take(160).collect::<String>()));
        }
    }
    let payload = &data["payload"]["data"];
    if let Some(seconds) = data["seconds"]
        .as_u64()
        .or_else(|| payload["duration_secs"].as_u64())
    {
        facts.push(fact(en("Duration"), elapsed(seconds.min(604800))));
    }
    let current = &data["current"];
    let frames = &current["gameplay"]["frames"];
    for (name, reading, unit) in [
        (en("Average FPS"), &data["fps"], "fps"),
        (en("1% low"), &data["low_1"], "fps"),
        (en("Median frame time"), &frames["p50_ms"], "ms"),
        (en("99th percentile"), &frames["p99_ms"], "ms"),
        (en("Longest frame"), &frames["max_ms"], "ms"),
    ] {
        if let Some(n) = reading.as_f64().filter(|n| (0.0..=86400000.0).contains(n)) {
            facts.push(fact(name, format!("{n:.2} {unit}")));
        }
    }
    for (label, key) in [(en("Peak RAM"), "rss_mib"), (en("Peak VRAM"), "vram_mib")] {
        if let Some(peak) = list(&current["minutes"])
            .filter_map(|m| m["memory"][key].as_u64())
            .max()
        {
            facts.push(fact(label, format!("{peak} MiB")));
        }
    }
    for (name, value) in [
        (en("Outcome"), &data["outcome"]),
        (en("Outcome"), &payload["outcome"]),
        (en("Signature"), &data["signature"]),
        (en("Signature"), &payload["crash"]["signature"]),
        (en("GPU fault"), &payload["gpu"]["finding"]),
        (en("What happened"), &payload["actual"]),
        (en("Expected result"), &payload["expected"]),
    ] {
        if let Some(t) = value.as_str() {
            facts.push(fact(name, t.chars().take(1024).collect::<String>()));
        }
    }
    let files = list(&report["files"])
        .enumerate()
        .map(|(i, f)| {
            let format = text(&f["kind"]).chars().take(12).collect::<String>();
            let kib = f["bytes"].as_u64().unwrap_or_default().div_ceil(1024);
            s(format!("{}  {}  {kib} KiB", i + 1, format.to_uppercase()))
        })
        .collect();
    let mut body = serde_json::to_string_pretty(data).unwrap_or_default();
    if body.len() > 16384 {
        body.truncate(body.floor_char_boundary(16384));
        body.push_str("\n…");
    }
    SharedReport {
        key: s(id),
        kind: s(kind(text(&report["kind"]))),
        facts: model(facts),
        files: model(files),
        body: s(body),
    }
}

fn save(id: &str, file: i32, path: &std::path::Path) -> Result<()> {
    let bytes = if let Ok(index) = usize::try_from(file) {
        let (meta, bytes) = studio::report_file(id, index)?;
        ensure!(
            bytes.len() as u64 == meta.bytes
                && format!("{:x}", Sha256::digest(&bytes)) == meta.sha256,
            "Attachment verification failed."
        );
        bytes
    } else {
        studio::report_json(id)?
    };
    ensure!(pengvin_mesh::Home::project().online(), "Sharing is paused.");
    crate::diagnostics::save_copy(path, &bytes)?;
    Ok(())
}

impl App {
    pub(super) fn wire_studio(self: &Rc<Self>) {
        let ui = self.ui.global::<Dashboard>();
        ui.on_filter(|rows, query, category| {
            let q = query.to_lowercase();
            let expected = ["performance", "stability", "crash", "bug"]
                .get(category.wrapping_sub(1) as usize)
                .map(|k| kind(k));
            model(
                rows.iter()
                    .filter(|r| {
                        expected.is_none_or(|e| r.kind.as_str() == e)
                            && matches_search(&r.search, &q)
                    })
                    .collect(),
            )
        });
        let me = self.clone();
        ui.on_show(move |pane| {
            let ui = me.ui.global::<Dashboard>();
            if !ui.get_publishing() && me.request_studio(Action::Reports(pane == 1)) {
                me.experiment_nav().invoke_reset();
                ui.set_report(Default::default());
                ui.set_reports(Default::default());
                ui.set_error(Default::default());
                ui.set_pane(pane);
            }
        });
        let me = self.clone();
        ui.on_publish(move |title, baseline, candidate, machines, scenario, gpu| {
            let ui = me.ui.global::<Dashboard>();
            if !ui.get_can_publish() || ui.get_publishing() {
                return;
            }
            let draft = Draft {
                title: title.to_string(),
                baseline: baseline.to_string(),
                candidate: candidate.to_string(),
                machines: machines.trim().parse().unwrap_or_default(),
                scenario,
                gpu,
            };
            if me.request_studio(Action::Publish(draft)) {
                ui.set_error(Default::default());
                ui.set_publishing(true);
            }
        });
        let me = self.clone();
        ui.on_read(move |id| {
            me.request_studio(Action::Read(id.to_string()));
        });
        let me = self.clone();
        ui.on_save(move |id, index| {
            let report = me.ui.global::<Dashboard>().get_report();
            if report.key != id || id.is_empty() || me.privacy().get_blocked() {
                return;
            }
            let name = if index < 0 {
                "report.json".to_string()
            } else {
                let Some(file) = report.files.row_data(index as usize) else {
                    return;
                };
                let ext = file.split_whitespace().nth(1).unwrap_or("").to_lowercase();
                let ext = if crate::diagnostics::EXTENSIONS.contains(&ext.as_str()) {
                    ext.as_str()
                } else {
                    "bin"
                };
                format!("attachment-{}.{ext}", index + 1)
            };
            let Some(path) = pengvin_gui::pick_save_file(
                &super::super::worded(&me.ui, en("Save file"), &[]),
                &name,
            ) else {
                return;
            };
            let id = id.to_string();
            std::thread::spawn(move || {
                let result = save(&id, index, &path);
                post(move |app| match result {
                    Ok(()) => app.success(super::super::worded(&app.ui, en("File saved"), &[])),
                    Err(error) => app.app().set_message(s(error.to_string())),
                });
            });
        });
    }

    pub(super) fn clear_research(&self) {
        let ui = self.ui.global::<Dashboard>();
        ui.set_pane(0);
        ui.set_publishing(false);
        ui.set_can_publish(false);
        ui.set_can_read(false);
        ui.set_synced(0);
        ui.set_research(false);
        ui.set_report(Default::default());
        ui.set_reports(Default::default());
    }

    pub(super) fn show_research(&self, data: &Value) {
        let ui = self.ui.global::<Dashboard>();
        let can_read = data["can_read"] == true;
        let can_publish = data["publish"] == true;
        ui.set_research(data["research"] == true);
        ui.set_synced(data["synced"].as_i64().unwrap_or_default() as i32);
        ui.set_can_publish(can_publish);
        ui.set_can_read(can_read);
        if (!can_read && ui.get_pane() == 1) || (!can_publish && ui.get_pane() == 2) {
            ui.set_pane(0);
        }
        if can_read && ui.get_pane() == 1 {
            let rows = items(&data["reports"]);
            let current = ui.get_report();
            if !current.key.is_empty()
                && !rows.iter().any(|r| text(&r["id"]) == current.key.as_str())
            {
                ui.set_report(Default::default());
            }
            ui.set_reports(model(rows.iter().map(row).collect()));
        } else {
            ui.set_report(Default::default());
            ui.set_reports(Default::default());
        }
    }
}
