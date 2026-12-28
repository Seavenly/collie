// Built-in Quick Review. Provider selection and mutation authority live in Rust.
const review = ctx.agent("reviewer", "Review all five lenses. Keep only consequential, critical or important findings. Escalate risky scope.");
return ctx.agent("auditor", "Independently try to refute every finding and look for missing defects, even when the set is empty.", review);
