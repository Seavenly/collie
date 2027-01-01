//! Reserve enough time for critique and synthesis even when providers slow
//! down. Estimates use observed step latency including worker queue time.
use super::*;

pub(super) struct Allocation {
    pub work_until: Instant,
    pub challenge_until: Instant,
    pub estimate: Duration,
}

impl Allocation {
    pub fn new(steps: &[V], end: Instant, seconds: u64) -> Self {
        let mut samples = steps
            .iter()
            .filter_map(|s| {
                let start = s["queuedAt"].as_i64().or_else(|| s["started"].as_i64())?;
                let finish = s["finished"].as_i64()?;
                Some((finish - start).max(1) as u64)
            })
            .collect::<Vec<_>>();
        samples.sort_unstable();
        let p75 = samples
            .get(samples.len() * 3 / 4)
            .copied()
            .unwrap_or((seconds / 8).max(1));
        let estimate = Duration::from_secs(p75);
        let floor = (seconds / 8).clamp(8, 60);
        let reserve = (p75 * 3).max(floor).min(seconds / 2);
        Self {
            work_until: end - Duration::from_secs(reserve),
            challenge_until: end - Duration::from_secs((reserve * 3 / 5).max(1)),
            estimate,
        }
    }
}

pub(in crate::workflows) fn progress(run: &V) -> V {
    let steps = list(&run["steps"]);
    let mut questions = Vec::new();
    let mut latest = "";
    let mut last = 0;
    let mut claims = HashSet::new();
    let mut sources = HashSet::new();
    let mut rounds = 0;
    for step in steps {
        if step["lens"] == PLAN {
            rounds += 1;
        }
        if step["lens"] != WORK {
            continue;
        }
        if matches!(step["state"].as_str(), Some("queued" | "running")) {
            if let Some(q) = step["task"].as_str() {
                questions.push(q.chars().take(180).collect::<String>());
            }
        } else if step["state"] == "complete" {
            for f in list(&step["output"]["findings"]) {
                if let Some(claim) = f["claim"].as_str() {
                    claims.insert(evidence::normalized(claim));
                    if step["finished"].as_i64().unwrap_or_default() >= last {
                        latest = claim;
                        last = step["finished"].as_i64().unwrap_or_default();
                    }
                }
                if let Some(source) = f["source"].as_str() {
                    sources.insert(
                        evidence::web_source(source)
                            .map(|p| p.0)
                            .unwrap_or_else(|| source.to_owned()),
                    );
                }
            }
        }
    }
    let start = run["started"].as_i64().unwrap_or_else(now);
    let deadline = start + remaining(&run["research"], start) as i64;
    json!({"round":rounds,"phase":run["stage"],"deadline":deadline,
        "remainingCalls":run["calls"].as_u64().unwrap_or_default().saturating_sub(steps.len() as u64),
        "findings":claims.len(),"sources":sources.len(),"questions":questions,
        "latest":latest.chars().take(240).collect::<String>()})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_round_moves_cutoff_earlier_but_never_loses_the_final_reserve() {
        let end = Instant::now() + Duration::from_secs(120);
        let fast = Allocation::new(&[json!({"queuedAt":1,"finished":2})], end, 120);
        let slow = Allocation::new(&[json!({"queuedAt":1,"finished":22})], end, 120);
        assert!(slow.work_until < fast.work_until && fast.work_until < fast.challenge_until);
        assert!(slow.challenge_until < fast.challenge_until && fast.challenge_until < end);
        assert!(Allocation::new(&[], Instant::now(), 120).work_until < Instant::now());
    }
}
