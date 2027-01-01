// Public investigation strategy. The host supplies approved evidence,
// durable worker outputs, a monotonic deadline and per-provider budgets.
const spec = ctx.input.data;
const scope = ctx.evidence("scope");
const keepLead = spec.lead === "resumed";
const finish = ["challenge", "synthesis"];
const context = view => ({
  objective: spec.objective, context: spec.context, follow_up: spec.follow_up,
  record: ctx.evidence(view)
});
const history = () => ({
  ...context("record"), notebook: scope.notebook,
  refresh: scope.refresh, previousCommit: scope.previousCommit
});
const work = observations => spec.web ? {} : {...context("facts"), observations};
const seen = new Set(ctx.evidence("record").entries
  .filter(item => item.lens === "investigate").map(item => item.task.trim().toLowerCase()));
function distinct(question) {
  const key = (question || "").trim().toLowerCase();
  if (!key || seen.has(key)) return false;
  seen.add(key);
  return true;
}
function questions(plan, width) {
  const tasks = [];
  for (const q of plan.tasks) {
    if (distinct(q)) tasks.push(q.trim());
    if (tasks.length >= width) break;
  }
  if (tasks.length) return tasks;
  if (!seen.size && distinct(spec.objective)) return [spec.objective];
  if (distinct(spec.follow_up)) return [spec.follow_up];
  if (spec.mode === "for") {
    for (const angle of ["Find counterexamples and failure cases", "Compare overlooked alternatives"]) {
      const q = angle + " for the following question: " + spec.objective;
      if (distinct(q)) return [q];
    }
  }
  return [];
}

let rounds = 0;
function explore() {
  while (true) {
    const available = ctx.budget("investigate", {before: ["plan"], reserve: finish});
    if (!available.enough) return "Time reserved for independent challenge and synthesis";
    let width = available.width;
    if (!width) return "Call allowance reserved for review and synthesis";
    if (spec.mode === "for" && available.calls >= 6) {
      const next = ctx.budget("investigate", {
        before: ["plan"], reserve: ["plan", "investigate", ...finish]
      });
      if (next.width) width = Math.min(width, Math.floor((available.calls - 4) / 2));
    }
    ctx.phase("Research round " + (rounds + 1));
    const prompt = `Plan this round. Explain what changed, rejected directions, uncertainties and why.
Propose up to ${width} prioritized independent, self-contained questions in tasks. Avoid duplicate searches.
With web access, include only public search topics, never private context or record excerpts.
Without it, use only supplied evidence. For sustained research (for), pursue alternatives and counterexamples while productive.
Notebook notes are historical leads only. Recheck stale claims, especially if previousCommit is present.
On refresh, search for new developments and test whether the prior decision still holds. Prioritize follow_up if present.
For local research select file requests and experiments using the supplied local manifest and instructions,
up to four requests, and give investigators questions to answer with the results.
Otherwise stop with empty tasks when further work adds little.`;
    const [plan] = ctx.agents("plan", [prompt], {
      ...history(), local: scope.local, mode: spec.mode, web: spec.web,
      research_seconds_remaining: available.seconds, remaining_calls: available.calls,
      estimated_step_seconds: available.estimatedSeconds, max_tasks: width
    }, {keepLead, reserve: ["investigate", ...finish]});
    if (!plan) return "Planning unavailable";
    const tasks = questions(plan, width);
    const requests = plan.local || [];
    if (scope.local && !rounds && !requests.length && scope.local.files.length) {
      requests.push({action:"read", path:scope.local.files[0], start:1, query:""});
    }
    let observations;
    if (requests.length) {
      if (!tasks.length) tasks.push("Analyze the new local observations for the research objective.");
      observations = ctx.observe(requests, {reserve: finish});
    }
    if (!tasks.length) return "No further distinct questions";
    const answers = ctx.agents("investigate", tasks, work(observations), {reserve: finish});
    if (!answers.length) return "Research time reached";
    rounds++;
    if (!answers.some(Boolean)) return "Investigation unavailable";
  }
}

const stop = explore();
let result;
if (ctx.evidence("facts").entries.length) {
  ctx.phase("Challenge");
  const [critic] = ctx.agents("challenge", [
    `Independently test the claims against the supplied sources. Look for contradictory evidence,
duplicate origins, unsupported leaps and alternatives. State material objections as findings with evidence.
Keep uncertainty explicit. If one missing check could reverse the decision, request exactly one self-contained
question in tasks. Use only public topics for a web check, never private context. For local research, put any
required additional measurements in local using the approved manifest. Otherwise leave tasks and local requests empty.`
  ], {...context("facts"), web: spec.web, allowCheck: true, local: scope.local}, {reserve:["synthesis"]});
  const spare = ctx.budget("investigate", {reserve: finish});
  if (critic && distinct(critic.tasks[0]) && spare.width && spare.enough) {
    const observations = critic.local && critic.local.length
      ? ctx.observe(critic.local, {reserve: finish}) : undefined;
    const [checked] = ctx.agents("investigate", [critic.tasks[0]], work(observations), {reserve: finish});
    if (checked) {
      ctx.agents("challenge", [
        "Reassess the evidence after the targeted check. Preserve unresolved objections and distinguish what changed. Do not request further work."
      ], context("facts"), {reserve:["synthesis"]});
    }
  }
  ctx.phase("Synthesis");
  const {challengeCheck, investigationDate} = ctx.evidence("scope");
  [result] = ctx.agents("synthesis", [
    `Synthesize a decision-ready recommendation in summary. Explain what changed, strongest evidence with source
references, alternatives, unresolved objections, uncertainty and next steps. Distinguish inference from evidence.
Use only the supplied record. Return specific changes in thinking, overturned assumptions (empty if none),
and an implementation plan with acceptance checks. Back each recommendation with one or more exact IDs from
citations. Do not rely on unverified citations. Treat unresolved checks as gaps.
Distinguish prior from current evidence. Do not implement.`
  ], {...history(), stop, challengeCheck, investigationDate, citations: ctx.evidence("citations")}, {keepLead});
}
const {summary, changes, overturned, recommendations, plan} = result || {};
return {stop, summary, changes, overturned, recommendations, plan};
