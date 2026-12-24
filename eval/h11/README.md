# H11 live NVIDIA pilot

30 completed trials from the [H10 corpus](../h10/corpus.py), using live NVIDIA NIM responses. Each harness attempted each task twice in a fresh workspace. [Trial records](results/) contain actual provider token counts, tool outcomes, grading and exit status. No model responses or credentials are stored.

| Harness | Correct workspace | Clean completion | Requests | Input tokens | Output tokens | Total per trial | Median seconds |
|---|---:|---:|---:|---:|---:|---:|---:|
| DevCode 0.1.0-beta.1 | 10/10 | 5/10 | 74 | 191,594 | 4,750 | 19,634.4 | 17.79 |
| Pi 0.73.1 | 10/10 | 10/10 | 59 | 126,400 | 4,584 | 13,098.4 | 19.49 |
| Codex CLI 0.177.3 | 10/10 | 10/10 | 80 | 461,076 | 5,403 | 46,647.9 | 22.92 |

Independent acceptance, regression and file-scope checks all had to pass for a correct workspace. Clean completion additionally required a declared finish and exit 0. Only DevCode reports native verification through this adapter. Every DevCode run reported verified.

| Task | DevCode clean | Pi clean | Codex clean |
|---|---:|---:|---:|
| d02 even median | 0/2 | 2/2 | 2/2 |
| f02 pagination | 2/2 | 2/2 | 2/2 |
| r01 shared normalization | 1/2 | 2/2 | 2/2 |
| e03 trace retry delay | 0/2 | 2/2 | 2/2 |
| d01 concurrent counter | 2/2 | 2/2 | 2/2 |

All five DevCode exit-4 records show a failed edit or write before scope declaration, then successful declaration, write and verification. The other five declared scope before editing. The runner retains earlier policy denials. Preserve enforcement. Test scope-first guidance and expose recovered denials separately before considering exit semantics changes.

## Method and limits

- NVIDIA model `nvidia/nemotron-3.5-super-vl-120b-a12b`, temperature 0.2, 4,096 output cap per response, thinking disabled by request. One host broker, fixed endpoint, 2.05 seconds minimum between request starts, no paid fallback. Account confirmed free-only by owner. No quota stop. Billing balance was not queried.
- Disconnected CLI containers with a local relay. H10 uses a compatibility model alias internally. The broker overrides it for every inference. Codex Responses API calls were translated to Chat Completions. Codex ran without native sandbox inside the isolated container. No harness had the NVIDIA credential. Usage comes from the broker, not simulated CLI usage.
- All harnesses received the same task, allowed files and before/after test command. Hidden tests ran afterward in separate read-only containers. The five small Python tasks do not establish general superiority.
- 213 successful responses, 793,807 tokens in completed trials. One connectivity probe (20 tokens) and two incomplete attempts interrupted by HTTP 503 are excluded. Codex r01 trial 1 and DevCode f02 trial 2 restarted in fresh workspaces. Retries used backoff for transient service failures only. The trial watchdog increased from 300 to 600 seconds after the second interruption. Times include provider delays and exclude grading.
- The pilot image was removed after verification. Rebuilding requires the local H10 dependencies. Results are retained and the runner skips existing records. Any further live evaluation needs separate authorization.
