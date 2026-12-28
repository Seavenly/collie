// Adapt these questions to the evidence provided by the user.
ctx.phase("Independent perspectives");
const questions = ["Explain the intended behavior", "Find failure modes and missing evidence"];
const reviews = ctx.parallel(questions.map(task => ({role: "reviewer", task, data: ctx.input.data})));
ctx.artifact("perspectives", reviews.map(r => r && r.summary));
ctx.phase("Reconcile");
return ctx.agent("critic", "Summarize agreements, contradictions and unresolved questions. Treat null as missing coverage.", reviews);
