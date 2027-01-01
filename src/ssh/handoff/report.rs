use super::*;
fn gaps(series: &[u64]) -> impl Iterator<Item = u64> + '_ {
    series
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .filter(|gap| *gap >= GAP.as_millis() as u64)
}

pub(crate) fn details(profile: &SshProfile) -> Vec<(&'static str, String)> {
    let Some(run) = selected(key(profile)) else {
        return vec![];
    };
    let data = run.data.lock().unwrap();
    let end = data.end.unwrap_or_else(Instant::now).min(run.until());
    let status = if data.end.is_none() && end < run.until() {
        "Recording"
    } else {
        "Stopped"
    };
    let changes = data
        .events
        .iter()
        .filter(|(_, name)| *name == "network")
        .count();
    let mut rows = vec![(
        "Handoffs",
        format!("{status} · {} s · {changes} signals", run.ms(end) / 1000),
    )];
    for (label, times) in [("Rex probe", &data.rex), ("Server HTTP", &data.server)] {
        if times.is_empty() {
            rows.push((label, "No samples".into()));
            continue;
        }
        let longest = gaps(times).max().unwrap_or_default();
        rows.push((
            label,
            format!(
                "{} replies · {}",
                times.len(),
                if longest == 0 {
                    "no long gaps".into()
                } else {
                    format!("longest gap {longest} ms")
                }
            ),
        ));
    }
    rows
}

pub(crate) fn receipt(profile: &SshProfile) -> Option<&'static str> {
    selected(key(profile))?.data.lock().unwrap().save
}

fn json(run: &Run) -> String {
    let data = run.data.lock().unwrap();
    let end = data.end.unwrap_or_else(Instant::now).min(run.until());
    serde_json::json!({
        "format":"collie.handoffs.v1","version":crate::CLIENT_VERSION,
        "duration_ms":run.ms(end),"events_ms":data.events,
        "rex_ms":data.rex,"interactive_ms":data.interactive,"http_ms":data.server
    })
    .to_string()
}

pub(crate) fn export(profile: &SshProfile) -> String {
    selected(key(profile)).map_or_else(String::new, |run| json(&run))
}

pub(crate) fn save(profile: &SshProfile, worker: Option<crate::server_api::Worker>, server: String) {
    let Some(run) = selected(key(profile)) else {
        return;
    };
    if run.live() {
        return;
    }
    {
        let mut data = run.data.lock().unwrap();
        if data.save == Some("Saving…") {
            return;
        }
        data.save = Some("Saving…");
    }
    let job = run.clone();
    let result = std::thread::Builder::new()
        .name("collie-handoff-report".into())
        .spawn(move || {
            let ok = worker.is_some_and(|w| w.save_handoff(&server, &json(&job)).is_ok());
            job.data.lock().unwrap().save = Some(if ok {
                "Saved to server"
            } else {
                "Save unconfirmed"
            });
        });
    if result.is_err() {
        run.data.lock().unwrap().save = Some("Save failed");
    }
}
