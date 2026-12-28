// Flock's opt-in Review program. The server resolves this plan before
// approval, reserves the optional correction, and owns all publication.
const plan = ctx.input.data.review_plan;
const page = plan.overview && plan.page === "v2";

const format = " Put a short takeaway in summary. List every absence assertion in absences with a unique short id, claim and evidence (empty array if none). Rank 1 to 10 items by consequence with stable unique short ids. Each needs a title, before and after behavior, decision or tradeoff, declaration status against PR intent, changed head path and added line, and proof naming a test run, assertion read, or evidence gap. Set raised_by to the prior commenter only if confirmed, otherwise empty. Rate effort Light, Standard or Deep with reason based on blast radius, reversibility, architecture and tests.";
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
  const [critic, independent] = ctx.parallel([{
    role: "critic",
    task: "Adjudicate reports against independent obligations. Deduplicate by root cause, check consequence and tier, distinguish changed behavior from defects, preserve dissent and explain exclusions. Record unresolved scope decisions in summary. Use unique IDs." + scope,
    data: {reviews}
  }, ...(plan.ledger ? [overviewJob(ledger)] : [])]);
  if (!critic) throw Error("Critique failed. Inspect the individual lens results.");
  if (plan.ledger) overview = independent;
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
let pageCheck = null;
let corrected = false;
if (plan.check && overview) {
  ctx.phase("Check the overview");
  const original = {
    items: overview.items, takeaway: overview.summary, absences: overview.absences,
    effort: overview.effort, reason: overview.reason, entries: ledger?.entries ?? []
  };
  [pageCheck] = ctx.parallel([{
    role: "verifier", lens: "overview",
    task: "Check the overview against the diff and audit. Return one annotation with verdict and evidence for every key: takeaway, effort (including reason), item.<id> for each item, absence.<id> for each absence, ledger.<id> for every entry. Check proof, declaration, prior attribution and contradictions. Treat unproven absence as unsupported. Set finding to the related audited id or empty. Return only consequential missed outcomes in findings, local only.",
    data: {...original, audited}
  }]);
  if (pageCheck?.annotations.some(note => note.verdict !== "supported")) {
    ctx.phase("Correct the overview");
    const [replacement] = ctx.parallel([{
      role: "explainer", lens: "correction",
      task: "Check each disputed key against the code. Preserve all item, absence and ledger entry IDs. Return complete corrected items, absences and entries, keeping unaffected content unchanged. Leave entries empty when absent. For disputed claims you keep unchanged, give a response with the annotation id and evidence-based reason in responses. Return no findings." + format,
      data: {...original, corrections: pageCheck}
    }]);
    if (replacement) {
      pageCheck.annotations = replacement.checked;
      delete replacement.checked;
      for (const item of replacement.items) {
        item.corrected = pageCheck.annotations.some(n => n.id === "item." + item.id && n.state === "changed");
      }
      if (ledger) {
        ledger.entries = replacement.entries;
        delete ledger.summary;
        ledger.corrected = pageCheck.annotations.some(n => n.id.startsWith("ledger.") && n.state === "changed");
      }
      delete replacement.entries;
      overview = replacement;
      corrected = pageCheck.status === "applied" && pageCheck.annotations.some(n => n.state === "changed") &&
        !pageCheck.annotations.some(n => n.state === "open");
    }
  }
}
const details = {overview, ledger, page_check: pageCheck, corrected, verified};
return plan.full ? {audited, ...details} : {...audited, ...details};
