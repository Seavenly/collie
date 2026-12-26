import unittest
from unittest.mock import patch
import retry_release as retry


class TestRetry(unittest.TestCase):
    def test_runner_capacity_only(self):
        lost = dict(id=1, conclusion="cancelled", runner_name="", steps=[])
        def eligible(job=lost, attempt=1, message=retry.CAPACITY):
            return retry.eligible(attempt, [dict(conclusion="success"), job],
                                  lambda _: [dict(message=message)])
        self.assertTrue(eligible())
        self.assertTrue(eligible(attempt=2))
        self.assertFalse(eligible(attempt=3))
        self.assertFalse(eligible(message="User cancelled"))
        self.assertFalse(eligible(dict(lost, steps=[{"name":"sign"}])))
        self.assertFalse(eligible(dict(lost, runner_name="runner")))
        self.assertFalse(eligible(dict(lost, conclusion="timed_out")))
        self.assertFalse(retry.eligible(1, [lost, dict(lost, steps=[{}])],
                                       lambda _: [dict(message=retry.CAPACITY)]))

    @patch.dict("os.environ", RUN_ID="12", ATTEMPT="1")
    @patch("retry_release.time.sleep")
    @patch("retry_release.api")
    def test_race_with_manual_retry(self, api, sleep):
        for attempt in (1, 2):
            api.reset_mock()
            api.side_effect = [
                dict(jobs=[dict(id=4, conclusion="cancelled", steps=[])]),
                [dict(message=retry.CAPACITY)],
                dict(run_attempt=attempt, path=".github/workflows/release.yml",
                     conclusion="failure", head_branch="main", event="workflow_dispatch"), None]
            retry.main()
            if attempt == 1:
                api.assert_called_with("actions/jobs/4/rerun", "POST")
            else:
                self.assertEqual(api.call_count, 3)


if __name__ == "__main__":
    unittest.main()
