import unittest

from leaderboard import metrics


class LeaderboardTests(unittest.TestCase):
    def test_metrics_include_failed_cost_and_exclude_unsupported(self):
        row = dict(task="a", scenario="correct", success=True, duration_ms=10, false_completion=False,
                   unrelated=[], verification_calls=1, verification_successes=1,
                   harness_result={"verified": True}, recovery_attempts=0,
                   serialized_request_tokens=100, requests=1, tool_calls=1,
                   cost_nusd=10, failures=[])
        failed = dict(row, success=False, duration_ms=20, false_completion=True, failures=["acceptance"])
        result = metrics([row, failed, dict(row, unsupported="no equivalent")])
        self.assertEqual(result["simulated_nusd_per_success"], 20)
        self.assertEqual(result["wire_tokens_per_success"], 200)
        self.assertEqual(result["trial_agreement"], 0)
        self.assertEqual(result["p95_ms"], 20)
        self.assertEqual(result["unsupported"], 1)
        self.assertEqual(metrics([dict(row, unsupported="no equivalent")]), {"unsupported": 1})
