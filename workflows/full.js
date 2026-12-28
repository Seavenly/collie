const lenses = ["security", "correctness", "design", "tests", "observability"];
const batch = ctx.parallel([
  ...lenses.map(lens => ({role: "reviewer", task: "Review " + lens, lens})),
  {
    role: "explainer",
    task: "Orient the reader. List observable guarantees, removals, evidence of replacements and deliberate changes. Cover risks and trade-offs."
  }
]);
const reviews = batch.slice(0, lenses.length).flatMap((result, i) =>
  result ? [{lens: lenses[i], result}] : []
);
if (!reviews.length) throw Error("No reviewer returned");
const ledger = batch[lenses.length];
const critique = ctx.agent("critic",
  "Merge duplicates by root cause, resolve severity against concrete consequences, record disputes and preserve dissent. Explain exclusions. Separate scope decisions from defects.",
  {reviews, ledger});
const verified = ctx.agent("verifier",
  "Disprove each candidate against evidence, base rules and stated intent. Retain verified issues. Explain exclusions in summary. Report missing proof as a gap.",
  critique);
const audited = ctx.agent("auditor",
  "Check every finding and independently look for missing defects.", verified);

// An explanation failure must leave the validated review available.
const [overview] = ctx.parallel([{
  role: "explainer",
  task: "Explain the change, risks, trade-offs and removed behavior. Cite evidence. Use the final audit for severity and keep disputed findings separate.",
  data: {ledger, audited}
}]);
if (!overview) return {audited, overview: null};
const [checked] = ctx.parallel([{
  role: "verifier",
  task: "Check each overview claim against the diff and audit. Return a corrected overview in summary. Remove unsupported claims and report unresolved ones as gaps.",
  data: {overview, audited}
}]);
return {audited, overview: checked};
