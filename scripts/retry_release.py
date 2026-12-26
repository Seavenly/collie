"""Retry only jobs that GitHub could not start on a hosted runner."""
import json
import os
import subprocess
import time

CAPACITY = "The job was not acquired by Runner of type hosted even after multiple attempts"


def api(path, method="GET"):
    result = subprocess.check_output(
        ["gh", "api", "--method", method, "repos/Seavenly/collie/" + path])
    return json.loads(result) if result.strip() else None


def eligible(attempt, jobs, annotations):
    if not 1 <= attempt <= 2:
        return False
    failed = [job for job in jobs if job["conclusion"] not in ("success", "skipped")]
    # Never replay a signing or publishing step that actually started, a
    # cancelled run, a failed test, or a mixed failure.
    return bool(failed) and all(
        job["conclusion"] in ("cancelled", "failure")
        and not job.get("runner_name") and not job["steps"]
        and any(a["message"] == CAPACITY for a in annotations(job["id"]))
        for job in failed
    )


def main():
    run = "actions/runs/" + str(int(os.environ["RUN_ID"]))
    attempt = int(os.environ["ATTEMPT"])
    jobs = api(f"{run}/attempts/{attempt}/jobs?per_page=100")["jobs"]
    if not eligible(attempt, jobs, lambda job: api(f"check-runs/{job}/annotations")):
        print("No eligible runner acquisition failure.")
        return
    time.sleep(30 * attempt)
    info = api(run)
    if (info["run_attempt"] == attempt and info["conclusion"] == "failure"
            and info["path"] == ".github/workflows/release.yml"
            and info["head_branch"] == "main" and info["event"] == "workflow_dispatch"):
        # An unassigned job is often marked cancelled even though the run
        # failed. Address it directly, just like gh run rerun --job.
        lost = [job["id"] for job in jobs if job["conclusion"] in ("cancelled", "failure")]
        path = f"actions/jobs/{lost[0]}/rerun" if len(lost) == 1 else run + "/rerun-failed-jobs"
        api(path, "POST")
        print("Requested a retry for unassigned jobs and their dependents.")


if __name__ == "__main__":
    main()
