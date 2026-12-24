"""Public smoke assertions for real harness trials. Hidden checks remain separate."""
PUBLIC = {
    "d01": """import threading
c = a.Counter()
ts = [threading.Thread(target=lambda: [c.increment() for _ in range(30)]) for _ in range(4)]
for t in ts: t.start()
for t in ts: t.join()
self.assertEqual(c.get(), 120)""",
    "d02": "self.assertEqual(a.median([1, 2]), 1.5)",
    "d03": """calls = []
def flaky():
    calls.append(1)
    if len(calls) == 1: raise ValueError()
    return 4
self.assertEqual(a.retry(flaky, 2), 4)""",
    "d04": "self.assertFalse(a.valid(5, 5))",
    "d05": """from pathlib import Path
with self.assertRaises(ValueError): a.resolve(Path.cwd(), '../outside')""",
    "f01": "self.assertEqual(a.build_parser().parse_args([]).limit, 50)",
    "f02": "self.assertEqual(a.paginate([1, 2], 0, 1), ([1], 1))",
    "f03": "self.assertIs(a.parse_bool('true'), True)",
    "f04": "self.assertEqual(a.export_csv([['a']]), 'a\\n')",
    "f05": "self.assertEqual(a.filter_min([1, 3], 2), [3])",
    "r01": "self.assertEqual(a.normalize(' A B '), 'a-b')",
    "r02": "self.assertEqual(a.positive(3), 3)",
    "r03": "self.assertEqual(a.parse('a, b'), ['a', 'b'])",
    "r04": "self.assertEqual(a.format_error(400, 'bad'), '400: bad')",
    "r05": "self.assertEqual(a.tax(20), 2)",
    "e01": "self.assertIsInstance(answer()['timeout'], (int, float))",
    "e02": "self.assertIsInstance(answer()['backend'], str)",
    "e03": "self.assertIsInstance(answer()['delay'], (int, float))",
    "e04": "self.assertIsInstance(answer()['format'], str)",
    "e05": "self.assertIsInstance(answer()['size'], (int, float))",
}
