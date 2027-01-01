// Flock's opt-in Review program. The server resolves this plan before
// approval, reserves the optional correction, and owns all publication.
const plan = ctx.input.data.review_plan;
const page = plan.overview && plan.page === "v2";

const format = " Produce the pr-v2 overview following the supplied explainer and figure kit. Put takeaway in summary, effort level in effort, deciding phrase in reason. Put title, dimensions, note, structure, proof, units, open_questions and terms in page. Put ranked items in items. Give absence checks stable ids in absences with search and evidence (the result). Record only searches supported by supplied evidence. Use empty strings and lists for optional fields, including both fields of an unused figure or already_raised. Supply the before/after structure figure and bespoke item figures where they explain different aspects. Return no findings.";
const overviewJob = ledger => ({
  role: "explainer", lens: page ? "walkthrough" : "legacy",
  task: page
    ? "Independently explain the PR to a maintainer new to this subsystem. Describe the actual before and after behavior, public contracts, design choices, tradeoffs, risks, test evidence and questions. Trace each removed or weakened guarantee from the ledger, name deliberate changes and mark concerns already raised in prior threads. Cite paths and lines, qualify unsupported absence claims and give an effort estimate. Return no review verdict or findings." + format
    : "Write a concise walkthrough for a maintainer new to the code. Explain design decisions and tradeoffs with path and line references. Put the walkthrough in summary, not findings.",
  data: ledger ? {entries: ledger.entries} : undefined
});
const ledgerJob = {
  role: "explainer", lens: "ledger",
  task: "Trace observable promises from removed code and tests. Follow each supplied removed candidate into its replacement. List promise, independent obligation, path:line, replacement evidence, declared change or suspected loss and what was not checked. Return one entry per removed_candidates.items id, including noise. Use old_file_context at diff_base for the old side and changed_file_context at head for the replacement. Cite path and line in evidence. Distinguish kept, changed, lost, moot, noise and unverified. Give the trigger and observable consequence in guarantee. If evidence is missing, mark unverified and specify what to check in next_check. Otherwise leave next_check empty. Never infer a requirement from deletion alone. Return no findings."
};
if (plan.regenerate) {
  const {audited, ledger} = ctx.input.savedReview;
  ctx.phase("Regenerate report");
  const job = overviewJob(ledger);
  job.data = {...job.data, audited};
  job.task += " Use the saved review as context. Preserve the original findings and verdict.";
  let [overview] = ctx.parallel([job]);
  if (overview?.invalidPage) {
    ctx.phase("Repair walkthrough");
    job.data = {...job.data, validation: overview.invalidPage};
    job.task += " The previous page failed validation. Regenerate the complete page from the saved evidence. Treat data.validation as diagnostics only. Remove unsupported claims, including claims about missing tests. Never invent searches.";
    [overview] = ctx.parallel([job]);
  }
  if (!overview || overview.invalidPage) throw Error("Overview failed");
  return explain(overview, ledger, audited);
}
const scope = " For delta reviews, report only defects introduced by delta. Use the full patch for new-side comment locations. Write body for the author, explaining the consequence and a concrete correction. Keep review notes, reasoning, and citations in evidence. Never quote credentials. Give each finding confidence between 0 and 1. For findings with the same root cause repeat one short explanatory phrase in cluster, otherwise leave cluster empty.";
const lenses = {
  security: "Check identity, authorization, privacy, untrusted inputs and trust boundaries.",
  correctness: "Trace state transitions, invariants, edge cases, ordering, concurrency, cancellation and recovery.",
  design: "Check public contracts, compatibility, ownership, dependency direction and complexity with a concrete consequence.",
  tests: "Check changed guarantees against tests and baseline expectations. Name the missing test and failure it would expose.",
  observability: "Trace error propagation, operational signals, redaction, diagnosis and recovery."
};
const jobs = plan.full
  ? plan.lenses.map(lens => ({
      role: "reviewer", lens,
      task: "Review through the " + lens + " lens. " + lenses[lens] + " State coverage, decisions, exclusions and uncertainty in summary. Avoid repeating existing threads." + scope
    }))
  : [{
      role: "reviewer",
      task: "Quick review across " + plan.lenses.join(", ") + ". Keep only consequential critical or important defects, cross-check likely intent and avoid duplicate prior comments. State what you did not verify. Escalate risky scope." + scope
    }];
ctx.phase("Independent review");
const alongside = plan.ledger ? [ledgerJob] : plan.overview && (page || !plan.full) ? [overviewJob()] : [];
const first = ctx.parallel([...jobs, ...alongside]);
let ledger = plan.ledger ? first[jobs.length] : null;
let overview = !plan.ledger && alongside.length ? first[jobs.length] : null;
const reviews = first.slice(0, jobs.length).flatMap((result, i) =>
  result ? [{lens: jobs[i].lens ?? "quick", result}] : []
);
if (!reviews.length) throw Error("No review lens returned");
const auditJob = data => ({
  role: "auditor",
  task: "Independently challenge each finding. Vote on every original id using keep, strike, strengthen or down_tier, with concrete evidence. Check the diff for up to three additional consequential misses, even if no original finding survived. Avoid repeating prior comments. State unresolved doubts." + scope,
  data
});
const unchecked = (result, reason) => ({
  ...result,
  posture: result.findings.some(f => f.tier === "important" || f.tier === "critical")
    ? "Changes requested" : "No blocking findings",
  contested: [], missed: [], audit_status: reason
});
let assessed = reviews[0].result;
let audited = null;
let verified = false;
if (plan.full) {
  ctx.phase("Critique and independent explanation");
  const critique = {
    role: "critic",
    task: "Adjudicate reports against independent obligations. Deduplicate by root cause, check consequence and tier, distinguish changed behavior from defects, preserve dissent and explain exclusions. Record unresolved scope decisions in summary. Use unique IDs." + scope,
    data: {reviews}
  };
  // Only the page check consumes both branches. Keep the same phase routes
  // for critique, verification and audit even if the walkthrough finishes late.
  const critic = plan.ledger
    ? ctx.overlap(critique, overviewJob(ledger), [jobs.map((_, i) => i), [jobs.length]])
    : ctx.parallel([critique])[0];
  if (!critic) throw Error("Critique failed. Inspect the individual lens results.");
  ctx.phase("Adversarial verification");
  const [checked] = ctx.parallel([{
    role: "verifier",
    task: "Try to disprove each candidate against base rules, intent and the changed lines. Keep only defensible findings. Explain exclusions, missing evidence and disputes in summary. Preserve IDs where possible." + scope,
    data: critic
  }]);
  assessed = checked ?? critic;
  verified = !!checked;
  const final = [...(plan.audit ? [auditJob(assessed)] : []),
    ...(plan.overview && !page ? [overviewJob()] : [])];
  if (final.length) {
    ctx.phase("Independent audit");
    const results = ctx.parallel(final);
    if (plan.audit) audited = results[0];
    if (plan.overview && !page) overview = results[results.length - 1];
  }
} else {
  const final = [...(plan.audit ? [auditJob(assessed)] : []),
    ...(plan.ledger ? [overviewJob(ledger)] : [])];
  if (final.length) {
    ctx.phase("Independent audit and explanation");
    const results = ctx.parallel(final);
    if (plan.audit) audited = results[0];
    if (plan.ledger) overview = results[results.length - 1];
  }
}
if (audited) audited.audit_status = "applied";
else audited = unchecked(assessed, plan.audit ? "failed" : "disabled");
// The reviewer and auditor align disputed findings themselves. The server
// derives each outcome. Only a disagreement neither concedes reaches the user.
if (audited.audit_status === "applied" && (audited.contested.length || audited.missed.length)) {
  ctx.phase("Align disputed findings");
  const disputes = {contested: audited.contested, missed: audited.missed};
  const [defence] = ctx.parallel([{
    role: "reviewer", lens: "defence",
    task: "An independent auditor disputes these findings. contested lists review findings the auditor voted to strike, with its evidence in audit. missed lists findings the auditor raised that the review did not report. Give exactly one position for every id in both lists. Concede when the auditor is right: the contested finding should be struck, or the missed finding is a real defect. Otherwise defend: keep the contested finding or reject the missed one with new concrete evidence citing path:line that answers the auditor's evidence. Do not repeat the original argument. Return no findings or verdicts.",
    data: disputes
  }]);
  let aligned = defence;
  if (defence?.outcomes.some(o => o.reviewer.stance === "defend")) {
    const [ruling] = ctx.parallel([{
      role: "auditor", lens: "verdict",
      task: "The reviewer answered your disputes in outcomes. Give exactly one ruling for every outcome whose reviewer stance is defend. Accept when the defence holds against the code: the contested finding is restored or the missed finding is withdrawn. Maintain your position only with concrete evidence citing path:line that the defence does not answer. Return no findings or verdicts.",
      data: {...disputes, outcomes: defence.outcomes}
    }]);
    aligned = ruling ?? defence;
  }
  if (aligned) {
    const outcomes = new Map(aligned.outcomes.map(o => [o.id, o]));
    const record = o => ({outcome: o.outcome, resolved: o.resolved, reviewer: o.reviewer, auditor: o.auditor});
    for (const f of audited.contested) {
      const o = outcomes.get(f.id);
      f.alignment = record(o);
      if (o.resolved) Object.assign(f, {resolution: o.outcome, resolved_by: "agents"});
    }
    const missed = [];
    for (const f of audited.missed) {
      const o = outcomes.get(f.id);
      f.alignment = record(o);
      if (o.outcome === "accepted") audited.findings.push({...f, origin: "audit"});
      else missed.push(f);
    }
    audited.missed = missed;
  }
}
// Only a finding on an added line can post inline. The reviewer moves a
// misplaced citation to the changed line, or confirms the defect lives in
// unchanged code, which the draft posts in the review body.
const placeable = [...audited.findings, ...audited.contested, ...audited.missed]
  .filter(f => f.anchored === false);
if (placeable.length) {
  ctx.phase("Place findings");
  const [placed] = ctx.parallel([{
    role: "reviewer", lens: "placement",
    task: "These findings cite a line that is not an added line in the patch, so they cannot post as inline comments. Give exactly one placement for every id. When the defect is introduced by changed code, set outside false and give the head path and added line where it starts. When the defect lives in code this PR leaves unchanged, set outside true and give the exact head path and line. Cite path:line in evidence. Do not change the finding itself. Return no findings.",
    data: {findings: placeable.map(({id, tier, path, line, body, evidence}) => ({id, tier, path, line, body, evidence}))}
  }]);
  const placements = new Map((placed?.placements ?? []).map(p => [p.id, p]));
  for (const f of placeable) {
    const p = placements.get(f.id);
    f.placement = p
      ? {state: p.state, from: p.from, evidence: p.evidence}
      : {state: "unplaced", from: {path: f.path, line: f.line}, evidence: "The placement step did not finish."};
    if (p) Object.assign(f, {path: p.path, line: p.line});
  }
}
if (plan.full && plan.ledger) overview = ctx.join();
const details = {...explain(overview, ledger, audited), verified};
return plan.full ? {audited, ...details} : {...audited, ...details};

function explain(overview, ledger, audited) {
  let pageCheck = null;
  let corrected = false;
  if (plan.check && overview) {
    ctx.phase("Check the overview");
    const original = {
      page: overview.page, items: overview.items, takeaway: overview.summary, absences: overview.absences,
      effort: overview.effort, reason: overview.reason, entries: ledger?.entries ?? []
    };
    [pageCheck] = ctx.parallel([{
      role: "verifier", lens: "overview",
      task: "Check the overview against the diff and audit. Include item figures in each check. Check all page fields, including all diagram labels, proof and timing. Return one annotation per page field named page.title, page.structure, page.dimensions, page.note, page.proof, page.units, page.open_questions, page.terms (including empty fields). Return one annotation with verdict and evidence for every key: takeaway, effort (including reason), item.<id> for each item, absence.<id> for each absence, ledger.<id> for every entry. Check proof, declaration, prior attribution and contradictions. Treat unproven absence as unsupported. Set finding to the related audited id or empty. Return only consequential missed outcomes in findings, local only.",
      data: {...original, audited}
    }]);
    if (pageCheck?.annotations.some(note => note.verdict !== "supported")) {
      ctx.phase("Correct the overview");
      const [replacement] = ctx.parallel([{
        role: "explainer", lens: "correction",
        task: "Check each disputed key against the code, including page fields and diagrams. Correct unsupported labels and geometry. Preserve all item, absence and ledger entry IDs. Return complete corrected items, absences and entries, keeping unaffected content unchanged. Leave entries empty when absent. In responses include exactly one id and evidence-based reason per unchanged disputed claim. Omit changed and supported claims. Return no findings." + format,
        data: {...original, corrections: pageCheck}
      }]);
      if (replacement) {
        pageCheck.annotations = replacement.checked;
        delete replacement.checked;
        if (ledger) {
          ledger.entries = replacement.entries;
          delete ledger.summary;
        }
        delete replacement.entries;
        overview = replacement;
        if (pageCheck.annotations.some(n => n.state === "changed" || n.state === "kept")) {
          ctx.phase("Recheck the overview");
          const [recheck] = ctx.parallel([{
            role: "verifier", lens: "recheck",
            task: "Recheck the overview claims you disputed, including page fields and diagram changes. For every annotation whose state is changed or kept, return one annotation with the same id. A changed claim was revised after your check. A kept claim is unchanged and reason gives the explainer's evidence for keeping it. Use supported when the claim now holds against the diff and audit. Otherwise give the remaining problem with concrete path:line evidence. Set finding to the related audited id or empty. Return no findings.",
            data: {
              page: overview.page, items: overview.items, takeaway: overview.summary, absences: overview.absences,
              effort: overview.effort, reason: overview.reason, entries: ledger?.entries ?? [],
              annotations: pageCheck.annotations, audited
            }
          }]);
          if (recheck) pageCheck.annotations = recheck.checked;
        }
        const revised = n => n.state === "changed" || n.response === "changed";
        for (const item of overview.items) {
          item.corrected = pageCheck.annotations.some(n => n.id === "item." + item.id && revised(n));
        }
        if (ledger) ledger.corrected = pageCheck.annotations.some(n => n.id.startsWith("ledger.") && revised(n));
        corrected = pageCheck.status === "applied" && pageCheck.annotations.some(revised) &&
          pageCheck.annotations.every(n => ["supported", "aligned", "reverted"].includes(n.state));
      }
    }
  }
  return {overview, ledger, page_check: pageCheck, corrected};
}
