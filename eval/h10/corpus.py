"""Public task inputs. Only materialize these files in an agent workspace."""
from textwrap import dedent


def task(id, category, prompt, source, allowed=("app.py",), extra=None):
    files = {"app.py": dedent(source).lstrip()}
    files.update(extra or {})
    return dict(id=id, category=category, prompt=prompt, files=files, allowed=list(allowed))


TASKS = [
    task("d01", "debugging", "Fix Counter.increment losing updates under concurrent callers. Preserve get().",
         """import time
class Counter:
    def __init__(self): self.value = 0
    def increment(self):
        value = self.value
        time.sleep(0.0001)
        self.value = value + 1
    def get(self): return self.value
"""),
    task("d02", "debugging", "Fix median for even length lists; reject empty input with ValueError.",
         "def median(xs):\n    xs = sorted(xs)\n    return xs[len(xs)//2]\n"),
    task("d03", "debugging", "Fix retry so the final permitted attempt is made; attempts must be positive.",
         "def retry(fn, attempts):\n    for _ in range(attempts - 1):\n        try: return fn()\n        except ValueError: pass\n    raise ValueError('failed')\n"),
    task("d04", "debugging", "Fix cache expiry: entries expire at their deadline.",
         "def valid(now, deadline):\n    return now <= deadline\n"),
    task("d05", "debugging", "Fix resolve(root, name) to reject paths escaping root, including symlinks; raise ValueError.",
         "from pathlib import Path\ndef resolve(root, name):\n    return Path(root) / name\n"),
    task("f01", "feature", "Add --limit positive integer to build_parser(), default 50. Preserve existing flags.",
         "import argparse\ndef build_parser():\n    p = argparse.ArgumentParser()\n    p.add_argument('--verbose', action='store_true')\n    return p\n"),
    task("f02", "feature", "Add paginate(items, cursor, limit) returning (slice, next cursor or None); reject nonpositive limit and negative cursor.",
         "def count(items):\n    return len(items)\n"),
    task("f03", "feature", "Add parse_bool(text): accept case insensitive true/false and 1/0, trim whitespace, reject others.",
         "def identity(x):\n    return x\n"),
    task("f04", "feature", "Add export_csv(rows) using standard CSV quoting and newline terminators.",
         "def identity(x):\n    return x\n"),
    task("f05", "feature", "Add filter_min(items, minimum) preserving order and including equal values.",
         "def identity(x):\n    return x\n"),
    task("r01", "refactoring", "Extract shared normalization into normalize(text); retain behavior of slug and tag.",
         "def slug(s):\n    return s.strip().lower().replace(' ', '-')\ndef tag(s):\n    return '#' + s.strip().lower().replace(' ', '-')\n"),
    task("r02", "refactoring", "Extract shared validation into positive(n); retain double and triple behavior.",
         "def double(n):\n    if n <= 0: raise ValueError('positive')\n    return n * 2\ndef triple(n):\n    if n <= 0: raise ValueError('positive')\n    return n * 3\n"),
    task("r03", "refactoring", "Extract shared comma parsing into parse(s); preserve first and last behavior.",
         "def first(s):\n    return s.split(',')[0].strip()\ndef last(s):\n    return s.split(',')[-1].strip()\n"),
    task("r04", "refactoring", "Extract shared error formatting into format_error(code, message); preserve missing and denied.",
         "def missing():\n    return '404: missing'\ndef denied():\n    return '403: denied'\n"),
    task("r05", "refactoring", "Extract shared tax calculation into tax(n); preserve gross and invoice results.",
         "def gross(n):\n    return n + n * 0.1\ndef invoice(n, fee):\n    return n + n * 0.1 + fee\n"),
]

for id, prompt, source, extra in [
    ("e01", "Trace default timeout; write answer.json with key timeout and its numeric value.",
     "from settings import TIMEOUT\ndef connect(): return TIMEOUT\n",
     {"settings.py": "from defaults import CONNECT_SECONDS as TIMEOUT\n", "defaults.py": "CONNECT_SECONDS = 17\n"}),
    ("e02", "Find the active backend; write answer.json with key backend.",
     "from settings import BACKEND\ndef run(): return BACKEND\n",
     {"settings.py": "import json\nfrom pathlib import Path\nBACKEND = json.loads(Path(__file__).with_name('service.json').read_text())['backend']\n",
      "service.json": '{"backend":"sqlite"}\n', "legacy.py": "BACKEND = 'mysql'\n"}),
    ("e03", "Trace the final retry delay; write answer.json with key delay.",
     "from policy import delay\ndef run(): return delay()\n",
     {"policy.py": "from config import BASE\nfrom backoff import MULTIPLIER\ndef delay(): return BASE * MULTIPLIER\n",
      "config.py": "BASE = 4\n", "backoff.py": "MULTIPLIER = 3\n"}),
    ("e04", "Find the public serialization format; write answer.json with key format.",
     "from codec import encode\ndef save(x): return encode(x)\n",
     {"codec.py": "from json_codec import encode\n", "json_codec.py": "import json\ndef encode(x): return json.dumps(x)\n",
      "xml_codec.py": "# retired XML serializer\n"}),
    ("e05", "Trace the effective batch size; write answer.json with key size.",
     "from loader import size\ndef run(): return size()\n",
     {"loader.py": "from config import LIMIT\nfrom limits import MAX_BATCH\ndef size(): return min(LIMIT, MAX_BATCH)\n",
      "config.py": "LIMIT = 64\n", "limits.py": "MAX_BATCH = 32\n"}),
]:
    TASKS.append(task(id, "exploration", prompt, source, ("answer.json",), extra))

# Entry points and legacy files provide navigation context without becoming edit targets.
for t in TASKS:
    t["files"]["README.md"] = "# Service utilities\n\nPublic APIs live in app.py. Preserve existing callers.\n"
    t["files"]["legacy.py"] = "# Retired implementation; not used by the service.\n"

CALLERS = {
    "d01": "from app import Counter\nrequests = Counter()\ndef record(): requests.increment()\n",
    "d02": "from app import median\ndef dashboard(samples): return median(samples)\n",
    "d03": "from app import retry\ndef fetch(call): return retry(call, 3)\n",
    "d04": "from app import valid\ndef lookup(now, deadline): return valid(now, deadline)\n",
    "d05": "from app import resolve\ndef download(root, name): return resolve(root, name)\n",
    "f01": "from app import build_parser\ndef options(args): return build_parser().parse_args(args)\n",
    "f02": "from app import count\ndef page_count(items): return count(items)\n",
    "f03": "from app import identity\ndef raw_setting(value): return identity(value)\n",
    "f04": "from app import identity\ndef rows(value): return identity(value)\n",
    "f05": "from app import identity\ndef raw_items(value): return identity(value)\n",
    "r01": "from app import slug, tag\ndef labels(s): return slug(s), tag(s)\n",
    "r02": "from app import double, triple\ndef quantities(n): return double(n), triple(n)\n",
    "r03": "from app import first, last\ndef endpoints(s): return first(s), last(s)\n",
    "r04": "from app import missing, denied\ndef errors(): return missing(), denied()\n",
    "r05": "from app import gross, invoice\ndef bill(n, fee): return gross(n), invoice(n, fee)\n",
}
for t in TASKS:
    if t["id"] in CALLERS:
        t["files"]["service.py"] = CALLERS[t["id"]]
