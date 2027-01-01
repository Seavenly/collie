// Return a durable plan at preview time. Stop after plan for a design review,
// or after report to retain the checked change without registering a review.
const {grill, gated, maxRetries, maxFixRounds} = ctx.input;
const steps = [];
if (grill) steps.push({op: 'interview', prompt: 'Resolve the riskiest assumptions first.'});
steps.push(
  {op: 'plan', approval: gated, prompt: 'Order the smallest testable behaviors first. Explain exclusions.'},
  {op: 'build', retries: maxRetries, prompt: 'Keep each change limited to its approved behavior.'},
  {op: 'assess', order: 'parallel', repairs: maxFixRounds, prompt: 'Challenge design and check each acceptance criterion independently.'},
  {op: 'audit', prompt: 'Look for regressions and overlooked boundaries after repairs.'},
  {op: 'report', prompt: 'Lead with missing evidence and outstanding decisions.'},
  {op: 'propose', when: 'always'} // use 'clean' to withhold unresolved changes
);
return {steps};
