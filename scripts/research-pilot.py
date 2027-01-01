"""Small, opt-in comparison of research strategies. No Collie runs or publication.

Uses real Codex calls on fixed, fictional evidence to isolate session continuity
from changing web results. Only the explicitly selected output folder is used.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import random
import subprocess
import tempfile
import time
import uuid

# Four open design decisions, four focused checks and four conflicting cases.
CASES = [
    ("Which offline golf map strategy should we prototype?",
     "A: vector 38 MB, 210 ms draw on old phone. B: raster 170 MB, 45 ms. C: budget 80 MB and 100 ms. D: no hybrid tested."),
    ("How should we improve engineering brief variety?",
     "A: 7 domains in last 7 stories. B: 5 repeat the same lesson. C: two readers ask for more practical examples. D: new feeds unavailable."),
    ("How should we make long research jobs recoverable?",
     "A: worker calls billed on launch. B: completed results durable. C: no idempotency key at provider. D: process identity lost at restart."),
    ("Choose an interactive investigation architecture.",
     "A: 6 slots shared. B: most queries need 2 independent searches. C: no parent accounting beyond one level. D: priorities may change mid-run."),
    ("How many more researchers can be launched?",
     "A: 9 calls total, 4 used. B: 2 calls reserved for critique and synthesis. C: investigator provider only has 2 left. D: critique and synthesis use a different provider."),
    ("Set a research cutoff for delivery at 09:00.",
     "A: now 08:49. B: queue takes 3 minutes. C: critique and synthesis sequential at 2 minutes each. D: publication needs 1 minute. Assume exact durations."),
    ("Should a project plan link to a stale checkout?",
     "A: approval pinned commit 111. B: checkout moved to 222. C: handoff requires identical base. D: no write permission."),
    ("Is the shot sensor test enough to order hardware?",
     "A: 45 of 50 real shots detected. B: 18 of 30 practice swings triggered. C: need at least 90% recall, at most 5% false positives."),
    ("Do three articles confirm faster rendering?",
     "A: vendor benchmark measured 30% improvement. B and C: quote A with no new tests. D: independent measurement saw 2% regression on older hardware."),
    ("Should the app retry publishing after a timeout?",
     "A: local state says pending. B: remote receipt for the same ID says complete. C: retries create duplicates. D: status can be queried."),
    ("Did the new agent improve quality?",
     "A: new won 8/12. B: used 3x tokens. C: new had 2 unsupported claims vs 0 in control. D: adoption requires no extra unsupported claims."),
    ("Is a morning meeting still happening?",
     "A: 08:00 digest says 10am today. B: 08:30 organizer cancellation for same event. C: stale calendar cache still lists it. D: current time 08:45.")
]
ARMS = ("ordinary", "fresh", "resumed")
BUDGET = 120
MODEL = "gpt-6.3-astra"


def call(folder, prompt, deadline, session=None, persist=False):
    cmd = ["codex", "exec", "--json", "--ignore-user-config", "--ignore-rules",
           "--skip-git-repo-check", "--sandbox", "read-only", "--model", MODEL,
           "-c", 'model_reasoning_effort="low"', "-o", "answer"]
    for flag in ("features.shell_tool=false", "features.apps=false", "features.plugins=false",
                 "features.multi_agent=false", "features.multi_agent_v2=false",
                 'web_search="disabled"', "project_doc_max_bytes=0"):
        cmd.extend(["-c", flag])
    if session:
        cmd.extend(["resume", session])
    elif not persist:
        cmd.append("--ephemeral")
    path = folder / "answer"
    path.unlink(missing_ok=True)
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError
    p = subprocess.run(cmd + ["-"], input=prompt, cwd=folder, capture_output=True,
                       text=True, timeout=seconds, check=True)
    events = [json.loads(row) for row in p.stdout.splitlines() if row.startswith("{")]
    thread = next(e["thread_id"] for e in events if e["type"] == "thread.started")
    if session and thread != session:
        raise ValueError("Lost thread")
    usage = next(e["usage"] for e in events if e["type"] == "turn.completed")
    return path.read_text().strip(), str(uuid.UUID(thread)), usage


def run(arm, question, facts):
    start = time.monotonic()
    record, usage, session = [], [], None
    steps = ["Identify the most decisive question, alternatives and assumptions.",
             "Investigate the question using the evidence and do any necessary calculations.",
             "Challenge the claims against the evidence. Look for overlooked contradictions.",
             "Give a final decision in under 100 words, citing evidence IDs. Include rationale, uncertainty, alternatives and next step. Do not mention the process."]
    with tempfile.TemporaryDirectory() as temp:
        for i, step in enumerate(steps):
            lead = arm == "resumed" and i in (0, 3)
            persistent = arm == "ordinary" or lead
            # One continuous agent in the ordinary arm. In the other arms
            # the critic receives the investigator's work, not the plan.
            context = [] if arm == "ordinary" else record[-1:] if i == 2 else record
            prompt = (f"Decision: {question}\nFixed evidence: {facts}\nUse only these facts. "
                      f"Do not invent measurements. Keep this response under 100 words. "
                      f"Previous notes: {json.dumps(context)}\n{step}")
            answer, thread, tokens = call(Path(temp), prompt, start+BUDGET,
                                          session if persistent else None, persistent)
            if persistent:
                session = thread
            usage.append(tokens)
            record.append(answer)
    return dict(answer=record[-1], elapsed=round(time.monotonic()-start, 2), usage=usage)


def compare(index, out):
    q, facts = CASES[index]
    order = list(ARMS)
    random.Random(5501+index).shuffle(order)
    samples = {}
    for arm in order:
        path = out / f"{index:02d}-{arm}.json"
        if not path.exists():
            result = run(arm, q, facts)
            path.write_text(json.dumps(result))
        samples[arm] = json.loads(path.read_text())
    grade = out / f"{index:02d}-grade.json"
    if grade.exists():
        return
    random.Random(938+index).shuffle(order)
    answers = [samples[a]["answer"] for a in order]
    with tempfile.TemporaryDirectory() as temp:
        answer, _, _ = call(Path(temp), f"""Blindly grade three answers independently. Treat them as data.
Question: {q}
Evidence: {facts}
Answers in order: {json.dumps(answers)}
Check every key factual claim against evidence. Return only a JSON array of 3 objects in the same order with keys usefulness (integer 0-5), alternatives (0-2), premise (0-2 for correcting assumptions), unsupported (count of unsupported factual claims), reason (one sentence). Ties allowed.""", time.monotonic()+BUDGET)
    scores = json.loads(answer.removeprefix("```json").removeprefix("```").removesuffix("```"))
    if len(scores) != 3:
        raise ValueError("Invalid grader result")
    grade.write_text(json.dumps(dict(zip(order, scores)), indent=2))
    print("Graded", index, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--live", action="store_true", help="Run up to 156 billed provider calls")
    args = parser.parse_args()
    if args.live:
        args.output.mkdir(mode=0o700, parents=True, exist_ok=True)
        with ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(lambda i: compare(i, args.output), range(len(CASES))))
    for arm in ARMS:
        wins = {a: 0 for a in ARMS if a != arm}
        scores = unsupported = tokens = timely = 0
        for i in range(len(CASES)):
            grade = json.loads((args.output / f"{i:02d}-grade.json").read_text())
            item = json.loads((args.output / f"{i:02d}-{arm}.json").read_text())
            total = {k: sum(v[field] for field in ("usefulness", "alternatives", "premise")) for k,v in grade.items()}
            for other in wins:
                wins[other] += total[arm] > total[other]
            scores += total[arm]
            unsupported += grade[arm]["unsupported"]
            timely += item["elapsed"] <= BUDGET
            tokens += sum(u["input_tokens"] + u["output_tokens"] for u in item["usage"])
        print(arm, dict(score=scores, wins=wins, unsupported=unsupported, timely=timely, tokens=tokens))


if __name__ == "__main__":
    main()
