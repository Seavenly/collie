// Order eligible stories. The host still checks dependencies, conflicts,
// reservations and approvals before every wave. Omit delegate and child to
// finish with researched briefs. Delivery always requires separate approval.
const {stories, concurrency, unattended, maxRetries, maxFixRounds} = ctx.input;
const order = stories.sort((a,b) => b.unblocks - a.unblocks || a.rank - b.rank).map(s => s.key);
const child = {steps: [
  {op: 'plan', approval: false, prompt: 'Break the story into small verifiable behaviors.'},
  {op: 'build', retries: maxRetries, prompt: 'Stay within this story and preserve sibling changes.'},
  {op: 'assess', order: 'parallel', repairs: maxFixRounds, prompt: 'Check acceptance and possible integration conflicts.'},
  {op: 'audit', prompt: 'Check regressions and interactions with the approved base.'},
  {op: 'report', prompt: 'Highlight remaining dependencies and proof needed before merge.'},
  {op: 'propose', when: 'always'}
]};
return {steps: [
  {op: 'prioritize', order},
  {op: 'research', width: concurrency, batches: 2, prompt: 'Separate confirmed behavior from assumptions. Identify likely file conflicts.'},
  {op: 'delegate', approval: !unattended},
  {op: 'delivery'}
], child};
