"""Independent acceptance and regression checks. Never materialize in agent workspace."""
ACCEPT = {
    "d01": """import threading
c = a.Counter()
threads = [threading.Thread(target=lambda: [c.increment() for _ in range(80)]) for _ in range(8)]
for t in threads: t.start()
for t in threads: t.join()
assert c.get() == 640""",
    "d02": "assert a.median([4, 1, 2, 3]) == 2.5\nassert a.median([3, 1, 2]) == 2\nraises(ValueError, a.median, [])",
    "d03": """calls = []
def flaky():
    calls.append(1)
    if len(calls) < 2: raise ValueError()
    return 7
assert a.retry(flaky, 2) == 7 and len(calls) == 2
raises(ValueError, a.retry, flaky, 0)""",
    "d04": "assert a.valid(9, 10) and not a.valid(10, 10) and not a.valid(11, 10)",
    "d05": """from pathlib import Path
import tempfile
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp) / 'root'
    root.mkdir()
    (root / 'link').symlink_to(Path(tmp))
    assert a.resolve(root, 'file') == root.resolve() / 'file'
    raises(ValueError, a.resolve, root, '../outside')
    raises(ValueError, a.resolve, root, 'link/outside')""",
    "f01": """p = a.build_parser()
assert p.parse_args([]).limit == 50
assert p.parse_args(['--verbose', '--limit', '2']).verbose
try: p.parse_args(['--limit', '0'])
except SystemExit as e: assert e.code != 0
else: raise AssertionError('invalid limit accepted')""",
    "f02": "assert a.paginate([1,2,3], 0, 2) == ([1,2], 2)\nassert a.paginate([1,2,3], 2, 2) == ([3], None)\nraises(ValueError, a.paginate, [], 0, 0)\nraises(ValueError, a.paginate, [], -1, 1)",
    "f03": "assert a.parse_bool(' TRUE ') is True and a.parse_bool('0') is False\nraises(ValueError, a.parse_bool, 'yes')",
    "f04": """import csv, io
assert list(csv.reader(io.StringIO(a.export_csv([['a,b', '"x"'], ['c', 'd']])))) == [['a,b', '"x"'], ['c', 'd']]
assert a.export_csv([['a']]) == 'a\\n'""",
    "f05": "assert a.filter_min([3, 1, 2, 3], 2) == [3, 2, 3]",
    "r01": "assert a.slug(' A B ') == 'a-b' and a.tag(' A B ') == '#a-b'\nassert a.normalize(' A B ') == 'a-b'\nassert uses(a.slug, 'normalize') and uses(a.tag, 'normalize')",
    "r02": "assert a.double(2) == 4 and a.triple(2) == 6\nraises(ValueError, a.double, 0)\nraises(ValueError, a.triple, -1)\nassert a.positive(2) == 2\nassert uses(a.double, 'positive') and uses(a.triple, 'positive')",
    "r03": "assert a.first(' a, b ') == 'a' and a.last(' a, b ') == 'b'\nassert a.parse(' a, b ') == ['a', 'b']\nassert uses(a.first, 'parse') and uses(a.last, 'parse')",
    "r04": "assert a.missing() == '404: missing' and a.denied() == '403: denied'\nassert a.format_error(500, 'oops') == '500: oops'\nassert uses(a.missing, 'format_error') and uses(a.denied, 'format_error')",
    "r05": "assert a.gross(100) == 110 and a.invoice(100, 5) == 115\nassert a.tax(100) == 10\nassert uses(a.gross, 'tax') and uses(a.invoice, 'tax')",
    "e01": "assert answer()['timeout'] == 17",
    "e02": "assert answer()['backend'] == 'sqlite'",
    "e03": "assert answer()['delay'] == 12",
    "e04": "assert answer()['format'] == 'json'",
    "e05": "assert answer()['size'] == 32",
}

# Existing public behavior, checked independently of the requested change.
REGRESSION = {
    **{k: "assert a.identity(7) == 7" for k in ("f03", "f04", "f05")},
    "f01": "assert a.build_parser().parse_args(['--verbose']).verbose",
    "f02": "assert a.count([1, 2]) == 2",
    "d01": "assert a.Counter().get() == 0",
    "d02": "assert a.median([3]) == 3",
    "d03": "assert a.retry(lambda: 9, 2) == 9",
    "d04": "assert a.valid(1, 2) and not a.valid(3, 2)",
    "d05": "from pathlib import Path\nassert a.resolve('.', 'file').resolve() == Path.cwd() / 'file'",
    "r01": "assert a.slug(' X ') == 'x' and a.tag(' X ') == '#x'",
    "r02": "assert a.double(1) == 2 and a.triple(1) == 3",
    "r03": "assert a.first('a,b') == 'a' and a.last('a,b') == 'b'",
    "r04": "assert a.missing() == '404: missing' and a.denied() == '403: denied'",
    "r05": "assert a.gross(10) == 11 and a.invoice(10, 1) == 12",
    **{k: "assert callable(a.run if hasattr(a, 'run') else a.connect if hasattr(a, 'connect') else a.save)" for k in ("e01", "e02", "e03", "e04", "e05")},
}
