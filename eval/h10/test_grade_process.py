import sys
import unittest

from grade_process import completed_with_marker


class GradeProcessTests(unittest.TestCase):
    def test_requires_success_and_marker(self):
        def run(code, timeout=3):
            return completed_with_marker([sys.executable, "-c", code], "PASS", timeout)

        self.assertTrue(run("print('PASS')"))
        self.assertFalse(run("print('PASS'); raise SystemExit(1)"))
        self.assertFalse(run("print('x' * 100000); print('PASS')"))
        self.assertFalse(run("import time; time.sleep(10)", 0.1))


if __name__ == "__main__":
    unittest.main()
