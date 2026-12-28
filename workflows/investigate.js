// Example program for a PR. Declare reviewer and verifier.
ctx.phase("Discover subsystems");
const survey = ctx.agent("reviewer",
  "Identify affected subsystems. Put one representative change per subsystem in findings, with the subsystem in body.");
const areas = survey.findings.slice(0, 5);
ctx.artifact("scope", areas.map(f => f.path));
ctx.phase("Inspect each subsystem");
const results = ctx.parallel(areas.map(area => ({
  role: "reviewer", task: "Check this area for regressions. Return only concrete issues.", data: area
})));
const positive = results.filter(r => r && r.findings.length);
ctx.phase("Verify positive results");
const verified = ctx.parallel(positive.map(data => ({
  role: "verifier", task: "Try to disprove each issue. Return only supported findings.", data
})));
return {areas: areas.length, omitted: survey.findings.length - areas.length, verified};
