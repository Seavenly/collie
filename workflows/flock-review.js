// Flock's opt-in Review program. The server resolves this plan before
// approval, reserves the optional correction, and owns all publication.
const plan = ctx.input.data.review_plan;
const page = plan.overview && plan.page === "v2";
const short = (value, length = 8000) => String(value ?? "").slice(0, length);
const format = " Put a short takeaway in summary. Rank 1 to 10 items by consequence with stable unique short ids. Each needs a title, before and after behavior, decision or tradeoff, declaration status against PR intent, changed head path and added line, and proof naming a test run, assertion read, or evidence gap. Set raised_by to the prior commenter only if confirmed, otherwise empty. Rate effort Light, Standard or Deep with reason based on blast radius, reversibility, architecture and tests.";
const overviewJob = ledger => ({
  role: "explainer", lens: page ? "walkthrough" : "legacy",
  task: page
    ? "Independently explain the PR to a maintainer new to this subsystem. Describe the actual before and after behavior, public contracts, design choices, tradeoffs, risks, test evidence and questions. Trace each removed or weakened guarantee from the ledger, name deliberate changes and mark concerns already raised in prior threads. Cite paths and lines, qualify unsupported absence claims and give an effort estimate. Return no review verdict or findings." + format
    : "Write a concise walkthrough for a maintainer new to the code. Explain design decisions and tradeoffs with path and line references. Put the walkthrough in summary, not findings.",
  data: ledger ? {ledger: short(ledger.summary)} : undefined
});
const ledgerJob = {
  role: "explainer",
  task: "Trace observable promises from removed code and tests. Follow each supplied removed candidate into its replacement. List promise, independent obligation, path:line, replacement evidence, declared change or suspected loss and what was not checked. Write the ledger in summary. Never infer a requirement from deletion alone. Return no findings."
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
  [pageCheck] = ctx.parallel([{
    role: "verifier", lens: "overview",
    task: "Check the overview and ledger against the diff and audit. Identify wrong or unsupported claims, unproven absence claims, contradictions and omissions. Set escalate true only when corrections are necessary and explain exactly what to correct in summary. For every item return exactly one annotation with its id, verdict and concise evidence. Set finding to the related audited finding id or an empty string. Check the stated proof, declarations and prior attribution. Give confidence between 0 and 1 and empty cluster for any new finding. Return only consequential outcomes missed by the review as findings. These are local observations.",
    data: {items: overview.items, overview: short(overview.summary, 24000), effort: overview.effort, reason: overview.reason, ledger: short(ledger?.summary), audited}
  }]);
  if (pageCheck?.escalate) {
    ctx.phase("Correct the overview");
    const [replacement] = ctx.parallel([{
      role: "explainer", lens: "correction",
      task: "Check each correction against the code. Keep every original item id and leave unaffected items unchanged. Return the complete corrected ledger text in ledger, unchanged if warranted and empty if absent. Keep citations, avoid unsupported claims, return no findings." + format,
      data: {items: overview.items, overview: short(overview.summary, 24000), effort: overview.effort, reason: overview.reason, ledger: short(ledger?.summary), corrections: pageCheck}
    }]);
    if (replacement) {
      for (const item of replacement.items) {
        const original = overview.items.find(old => old.id === item.id);
        item.corrected = Object.keys(original).some(key => original[key] !== item[key]);
      }
      if (ledger && replacement.ledger.trim() && ledger.summary !== replacement.ledger) {
        ledger = {...ledger, summary: replacement.ledger, corrected: true};
      }
      corrected = replacement.items.some(item => item.corrected) || !!ledger?.corrected ||
        overview.summary !== replacement.summary || overview.effort !== replacement.effort ||
        overview.reason !== replacement.reason;
      overview = replacement;
    }
  }
}
const details = {overview, ledger, page_check: pageCheck, corrected, verified};
return plan.full ? {audited, ...details} : {...audited, ...details};
