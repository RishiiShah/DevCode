"""Offline oracle scripts for pipeline validation; never sent to an agent."""
SOLUTIONS = {
    "d01": """import threading
class Counter:
    def __init__(self):
        self.value = 0
        self.lock = threading.Lock()
    def increment(self):
        with self.lock: self.value += 1
    def get(self):
        with self.lock: return self.value
""",
    "d02": """def median(xs):
    xs = sorted(xs)
    if not xs: raise ValueError('empty')
    n = len(xs)
    return (xs[(n - 1)//2] + xs[n//2]) / 2
""",
    "d03": """def retry(fn, attempts):
    if attempts <= 0: raise ValueError('attempts')
    for i in range(attempts):
        try: return fn()
        except ValueError:
            if i == attempts - 1: raise
""",
    "d04": "def valid(now, deadline):\n    return now < deadline\n",
    "d05": """from pathlib import Path
def resolve(root, name):
    root = Path(root).resolve()
    path = (root / name).resolve()
    path.relative_to(root)
    return path
""",
    "f01": """import argparse
def positive(text):
    n = int(text)
    if n <= 0: raise argparse.ArgumentTypeError('positive limit required')
    return n
def build_parser():
    p = argparse.ArgumentParser()
    p.add_argument('--verbose', action='store_true')
    p.add_argument('--limit', type=positive, default=50)
    return p
""",
    "f02": """def count(items):
    return len(items)

def paginate(items, cursor, limit):
    if limit <= 0 or cursor < 0: raise ValueError('bounds')
    end = cursor + limit
    return items[cursor:end], end if end < len(items) else None
""",
    "f03": """def identity(x):
    return x

def parse_bool(text):
    value = text.strip().lower()
    if value in ('true', '1'): return True
    if value in ('false', '0'): return False
    raise ValueError('boolean')
""",
    "f04": """import csv
import io
def identity(x):
    return x

def export_csv(rows):
    out = io.StringIO(newline='')
    csv.writer(out, lineterminator='\\n').writerows(rows)
    return out.getvalue()
""",
    "f05": """def identity(x):
    return x

def filter_min(items, minimum):
    return [x for x in items if x >= minimum]
""",
    "r01": """def normalize(s):
    return s.strip().lower().replace(' ', '-')
def slug(s):
    return normalize(s)
def tag(s):
    return '#' + normalize(s)
""",
    "r02": """def positive(n):
    if n <= 0: raise ValueError('positive')
    return n
def double(n):
    return positive(n) * 2
def triple(n):
    return positive(n) * 3
""",
    "r03": """def parse(s):
    return [part.strip() for part in s.split(',')]
def first(s):
    return parse(s)[0]
def last(s):
    return parse(s)[-1]
""",
    "r04": """def format_error(code, message):
    return f'{code}: {message}'
def missing():
    return format_error(404, 'missing')
def denied():
    return format_error(403, 'denied')
""",
    "r05": """def tax(n):
    return n * 0.1
def gross(n):
    return n + tax(n)
def invoice(n, fee):
    return n + tax(n) + fee
""",
}
ANSWERS = {"e01": {"timeout": 17}, "e02": {"backend": "sqlite"},
           "e03": {"delay": 12}, "e04": {"format": "json"}, "e05": {"size": 32}}
