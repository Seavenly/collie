//! Serialized byte budgets, not token guarantees. Keep the shared patch
//! identical across reviewers and reserve room for downstream job data.
use super::*;

const KIB: usize = 1024;
const FALLBACK: usize = 384 * KIB;

pub(super) fn prompt(run: &V, route: &V) -> usize {
    let model = route["model"].as_str().unwrap_or_default();
    match route["provider"].as_str() {
        Some("codex") => {
            if let Some(tokens) = run["context_windows"][model].as_u64().filter(|n| *n > 0) {
                // Estimate three bytes per token and leave a quarter for
                // provider overhead, reasoning and the response.
                return (tokens.min(1_000_000) as usize * 9 / 4).min(768 * KIB);
            }
        }
        Some("claude") => {
            // CLI aliases don't expose a window at preview. These are host
            // policy tiers, not claims about a provider's actual capacity.
            if matches!(model, "opus" | "sonnet" | "fable")
                || model.starts_with("claude-opus-")
                || model.starts_with("claude-sonnet-")
            {
                return 448 * KIB;
            }
        }
        _ => {}
    }
    FALLBACK
}

pub(super) fn evidence(run: &V) -> usize {
    let profile = json!({"roles":run["routes"],"phases":run["phases"]});
    let smallest = models::routes(&profile)
        .iter()
        .map(|r| {
            models::concrete(&run["models"], r)
                .map(|route| prompt(run, &route))
                .unwrap_or(FALLBACK)
        })
        .min()
        .unwrap_or(FALLBACK);
    smallest * 2 / 3
}

pub(super) fn result(run: &V, job: &V) -> usize {
    if !matches!(run["program"].as_str(), Some("quick" | "full")) {
        return 48 * KIB;
    }
    // The first parallel batch can contain five reviewers plus a ledger
    // or walkthrough. Keep that combination below the VM's 512 KiB frame.
    match job["lens"].as_str() {
        Some("correction") => 192 * KIB,
        Some("ledger" | "walkthrough" | "overview" | "recheck") => 128 * KIB,
        _ => 64 * KIB,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_budget_includes_phase_overrides_and_resolved_models() {
        let mut run = json!({"routes":{"reviewer":{"provider":"codex","model":"astra-latest","effort":"high"}},
            "models":{"codex/astra-latest/high":"big"},"context_windows":{"big":1000000,"small":100000}});
        assert_eq!(evidence(&run), 512 * KIB);
        run["phases"] = json!({"2":{"reviewer":{"model":"small"}}});
        assert_eq!(evidence(&run), 150000);
        assert_eq!(
            prompt(&run, &json!({"provider":"codex","model":"unknown"})),
            FALLBACK
        );
    }
    #[test]
    fn review_frame_has_room_for_parallel_results() {
        let run = json!({"program":"full"});
        let size = |lens| result(&run, &json!({"lens":lens}));
        assert!(5 * size("security") + size("ledger") + 1024 < script::LIMIT as usize);
        assert!(size("correction") > size("walkthrough"));
        assert_eq!(result(&V::Null, &json!({"lens":"correction"})), 48 * KIB);
    }
}
