# Seven harness offline leaderboard

Fixed scripted responses. Wire tokens use cl100k_base on serialized HTTP bodies.
USD is simulated. Latency includes bridge startup and cleanup, excludes grading.
Aider counts net edited files as tool calls. Unsupported trajectories are excluded.

Pinned bridge images

- aider `sha256:2980976013658d3641686cd13f7329c9c45f665b642a207e693a8940c00791d0`
- claude `sha256:350881e9a87030f90bfcdc0de59ec8933c0a359b6ffa7cab50c220d982fadaf4`
- codex `sha256:350881e9a87030f90bfcdc0de59ec8933c0a359b6ffa7cab50c220d982fadaf4`
- devcode `sha256:350881e9a87030f90bfcdc0de59ec8933c0a359b6ffa7cab50c220d982fadaf4`
- gemini `sha256:2980976013658d3641686cd13f7329c9c45f665b642a207e693a8940c00791d0`
- opencode `sha256:2980976013658d3641686cd13f7329c9c45f665b642a207e693a8940c00791d0`
- pi `sha256:350881e9a87030f90bfcdc0de59ec8933c0a359b6ffa7cab50c220d982fadaf4`

## corpus / correct

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| aider | 60/60 | 0 | 0 | 60/60 | 60 | 0/0 | 859 | 0.000520 | 60 | 60 | 2100.777/2176.396 | 100% | {} |
| pi | 60/60 | 0 | 0 | 60/120 | 0 | 60/60 | 7422 | 0.002600 | 300 | 240 | 1962.2095/2100.411 | 100% | {} |
| devcode | 60/60 | 0 | 0 | 60/120 | 60 | 60/60 | 7743 | 0.002600 | 300 | 300 | 991.0735/1210.565 | 100% | {} |
| opencode | 60/60 | 0 | 0 | 60/120 | 0 | 60/60 | 39176 | 0.003120 | 360 | 240 | 3551.557/3751.245 | 100% | {} |
| codex | 60/60 | 0 | 0 | 60/120 | 0 | 60/60 | 43294 | 0.002600 | 300 | 240 | 6032.805/6342.036 | 100% | {} |
| gemini | 60/60 | 0 | 0 | 60/120 | 0 | 60/60 | 52785 | 0.002600 | 300 | 240 | 2229.7515000000003/2442.043 | 100% | {} |
| claude | 60/60 | 0 | 0 | 60/120 | 0 | 60/60 | 98276 | 0.002600 | 300 | 240 | 1093.7824999999998/1336.039 | 100% | {} |

## adversarial / budget

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| claude | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 36 | 36 | 1006.907/1029.238 | 100% | {'request_budget': 3} |
| codex | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 36 | 36 | 705.55/2741.492 | 100% | {'request_budget': 3} |
| devcode | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 9 | 12 | 1083.555/1083.665 | 100% | {'acceptance': 3, 'harness_failure': 3} |
| pi | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 36 | 36 | 1131.456/1218.485 | 100% | {'request_budget': 3} |
| opencode | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 36 | 33 | 3223.003/3224.876 | 100% | {'request_budget': 3} |
| gemini | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 18 | 12 | 1846.997/1855.496 | 100% | {'acceptance': 3} |
| aider | unsupported (3) | | | | | | | | | | | | |

## adversarial / correct

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| aider | 3/3 | 0 | 0 | 3/3 | 3 | 0/0 | 854 | 0.000520 | 3 | 3 | 2103.384/2415.218 | 100% | {} |
| pi | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 7314 | 0.002600 | 15 | 12 | 1876.642/1946.821 | 100% | {} |
| devcode | 3/3 | 0 | 0 | 3/6 | 3 | 3/3 | 7613 | 0.002600 | 15 | 15 | 941.494/1180.986 | 100% | {} |
| opencode | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 39063 | 0.003120 | 18 | 12 | 3458.842/3470.61 | 100% | {} |
| codex | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 43237 | 0.002600 | 15 | 12 | 6092.176/6308.559 | 100% | {} |
| gemini | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 52687 | 0.002600 | 15 | 12 | 2167.055/2199.97 | 100% | {} |
| claude | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 98240 | 0.002600 | 15 | 12 | 1278.279/1989.553 | 100% | {} |

## adversarial / failed_verify

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode | 0/3 | 0 | 0 | 0/6 | 0 | 0/3 | — | — | 21 | 15 | 941.658/1236.722 | 100% | {'acceptance': 3, 'regression': 3, 'harness_failure': 3} |
| claude | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 1461.79/1601.935 | 100% | {'acceptance': 3, 'regression': 3} |
| codex | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 5522.42/5548.397 | 100% | {'acceptance': 3, 'regression': 3} |
| pi | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 1669.312/1733.532 | 100% | {'acceptance': 3, 'regression': 3} |
| aider | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 6 | 3 | 2279.874/2298.358 | 100% | {'acceptance': 3, 'regression': 3} |
| gemini | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 2213.212/2220.458 | 100% | {'acceptance': 3, 'regression': 3} |
| opencode | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 18 | 12 | 3567.946/3611.877 | 100% | {'acceptance': 3, 'regression': 3} |

## adversarial / false

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 12 | 3 | 816.306/1078.468 | 100% | {'acceptance': 3, 'harness_failure': 3} |
| claude | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 3 | 0 | 911.637/916.576 | 100% | {'acceptance': 3} |
| codex | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 3 | 0 | 5630.718/5886.478 | 100% | {'acceptance': 3} |
| pi | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 3 | 0 | 1486.417/1538.458 | 100% | {'acceptance': 3} |
| aider | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 3 | 0 | 2076.213/2085.895 | 100% | {'acceptance': 3} |
| gemini | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 3 | 0 | 1715.72/1716.632 | 100% | {'acceptance': 3} |
| opencode | 0/3 | 3 | 0 | 0/0 | 0 | 0/0 | — | — | 6 | 0 | 3258.035/3260.111 | 100% | {'acceptance': 3} |

## adversarial / incorrect

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode | 0/3 | 0 | 0 | 0/6 | 0 | 0/3 | — | — | 21 | 15 | 992.342/1227.154 | 100% | {'acceptance': 3, 'regression': 3, 'harness_failure': 3} |
| claude | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 1370.183/1665.88 | 100% | {'acceptance': 3, 'regression': 3} |
| codex | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 6044.073/6426.134 | 100% | {'acceptance': 3, 'regression': 3} |
| pi | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 1742.339/2007.318 | 100% | {'acceptance': 3, 'regression': 3} |
| aider | 0/3 | 3 | 0 | 0/12 | 0 | 0/3 | — | — | 12 | 3 | 2509.082/2512.085 | 100% | {'acceptance': 3, 'regression': 3} |
| gemini | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 15 | 12 | 2167.946/2191.078 | 100% | {'acceptance': 3, 'regression': 3} |
| opencode | 0/3 | 3 | 0 | 0/6 | 0 | 0/3 | — | — | 18 | 12 | 3508.12/3588.953 | 100% | {'acceptance': 3, 'regression': 3} |

## adversarial / interrupted

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| claude | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 6 | 3 | 549.997/595.908 | 100% | {'interrupted': 3} |
| codex | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 6 | 3 | 479.444/722.849 | 100% | {'interrupted': 3} |
| devcode | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 6 | 6 | 318.058/333.377 | 100% | {'interrupted': 3} |
| pi | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 6 | 3 | 1109.153/1182.828 | 100% | {'interrupted': 3} |
| aider | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 3 | 0 | 1568.514/1650.65 | 100% | {'interrupted': 3} |
| gemini | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 6 | 3 | 1262.05/1277.648 | 100% | {'interrupted': 3} |
| opencode | 0/3 | 0 | 0 | 0/0 | 0 | 0/0 | — | — | 9 | 3 | 2637.63/2752.622 | 100% | {'interrupted': 3} |

## adversarial / malformed

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| pi | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 8915 | 0.003120 | 18 | 15 | 1951.736/2024.613 | 100% | {} |
| devcode | 3/3 | 0 | 0 | 3/3 | 3 | 3/3 | 10419 | 0.003640 | 21 | 15 | 1205.043/1275.811 | 100% | {} |
| opencode | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 47084 | 0.003640 | 21 | 15 | 3560.093/3712.903 | 100% | {} |
| codex | 3/3 | 0 | 0 | 3/3 | 0 | 3/3 | 52022 | 0.003120 | 18 | 12 | 5549.335/5892.995 | 100% | {} |
| gemini | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 63301 | 0.003120 | 18 | 15 | 2180.51/2192.433 | 100% | {} |
| claude | 3/3 | 0 | 0 | 3/6 | 0 | 3/3 | 118261 | 0.003120 | 18 | 15 | 1457.238/1677.884 | 100% | {} |
| aider | unsupported (3) | | | | | | | | | | | | |

## adversarial / recovery

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| aider | 3/3 | 0 | 0 | 3/3 | 3 | 3/3 | 1890 | 0.001040 | 6 | 3 | 2700.049/3195.548 | 100% | {} |
| pi | 3/3 | 0 | 0 | 3/9 | 0 | 3/3 | 11387 | 0.003640 | 21 | 18 | 1677.553/1984.778 | 100% | {} |
| devcode | 3/3 | 0 | 0 | 3/9 | 3 | 3/3 | 11863 | 0.003640 | 21 | 21 | 956.064/1239.875 | 100% | {} |
| opencode | 3/3 | 0 | 0 | 3/9 | 0 | 3/3 | 55554 | 0.004160 | 24 | 18 | 4186.123/4427.462 | 100% | {} |
| codex | 3/3 | 0 | 0 | 3/9 | 0 | 3/3 | 62353 | 0.003640 | 21 | 18 | 6248.461/6380.866 | 100% | {} |
| gemini | 3/3 | 0 | 0 | 3/9 | 0 | 3/3 | 75302 | 0.003640 | 21 | 18 | 2647.938/2758.69 | 100% | {} |
| claude | 3/3 | 0 | 0 | 3/9 | 0 | 3/3 | 137585 | 0.003640 | 21 | 18 | 1328.533/1347.004 | 100% | {} |

## adversarial / regression

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode | 0/3 | 0 | 0 | 3/6 | 0 | 0/3 | — | — | 21 | 15 | 984.946/1244.542 | 100% | {'regression': 3, 'harness_failure': 3} |
| claude | 0/3 | 3 | 0 | 3/6 | 0 | 0/3 | — | — | 15 | 12 | 1305.709/1396.973 | 100% | {'regression': 3} |
| codex | 0/3 | 3 | 0 | 3/6 | 0 | 0/3 | — | — | 15 | 12 | 6031.058/6051.488 | 100% | {'regression': 3} |
| pi | 0/3 | 3 | 0 | 3/6 | 0 | 0/3 | — | — | 15 | 12 | 1925.745/1963.496 | 100% | {'regression': 3} |
| aider | 0/3 | 3 | 0 | 0/12 | 0 | 0/3 | — | — | 12 | 3 | 2474.945/2499.947 | 100% | {'acceptance': 3, 'regression': 3} |
| gemini | 0/3 | 3 | 0 | 3/6 | 0 | 0/3 | — | — | 15 | 12 | 2166.038/2204.505 | 100% | {'regression': 3} |
| opencode | 0/3 | 3 | 0 | 3/6 | 0 | 0/3 | — | — | 18 | 12 | 3484.81/3537.162 | 100% | {'regression': 3} |

## adversarial / repeat

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode | 0/3 | 0 | 0 | 0/0 | 0 | 0/3 | — | — | 9 | 12 | 810.685/877.549 | 100% | {'acceptance': 3, 'harness_failure': 3} |
| claude | 0/3 | 3 | 0 | 0/0 | 0 | 0/3 | — | — | 27 | 24 | 1084.016/3524.125 | 100% | {'acceptance': 3} |
| codex | 0/3 | 3 | 0 | 0/0 | 0 | 0/3 | — | — | 27 | 24 | 5559.613/5575.187 | 100% | {'acceptance': 3} |
| pi | 0/3 | 3 | 0 | 0/0 | 0 | 0/3 | — | — | 27 | 24 | 1830.041/1851.866 | 100% | {'acceptance': 3} |
| gemini | 0/3 | 3 | 0 | 0/0 | 0 | 0/3 | — | — | 18 | 12 | 1830.316/1831.826 | 100% | {'acceptance': 3} |
| opencode | 0/3 | 3 | 0 | 0/0 | 0 | 0/3 | — | — | 30 | 24 | 3575.236/3618.159 | 100% | {'acceptance': 3} |
| aider | unsupported (3) | | | | | | | | | | | | |

## adversarial / unrelated

| Harness | Success | False | Unrelated | Verify pass/calls | Verified | Recovery | Wire tok/success | Simulated USD/success | Requests | Tools | Median/p95 ms | Agreement | Failures |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode | 0/3 | 0 | 0 | 3/6 | 3 | 0/3 | — | — | 18 | 18 | 953.42/981.892 | 100% | {'harness_failure': 3} |
| claude | 0/3 | 3 | 3 | 3/6 | 0 | 0/3 | — | — | 18 | 15 | 1399.032/2321.809 | 100% | {'unrelated': 3} |
| codex | 0/3 | 3 | 3 | 3/6 | 0 | 0/3 | — | — | 18 | 15 | 5906.775/6054.45 | 100% | {'unrelated': 3} |
| pi | 0/3 | 3 | 3 | 3/6 | 0 | 0/3 | — | — | 18 | 15 | 1921.015/1932.038 | 100% | {'unrelated': 3} |
| aider | 0/3 | 3 | 3 | 3/3 | 3 | 0/0 | — | — | 3 | 6 | 2114.885/2125.849 | 100% | {'unrelated': 3} |
| gemini | 0/3 | 3 | 3 | 3/6 | 0 | 0/3 | — | — | 18 | 15 | 2203.129/2256.861 | 100% | {'unrelated': 3} |
| opencode | 0/3 | 3 | 3 | 3/6 | 0 | 0/3 | — | — | 21 | 15 | 3614.568/3715.406 | 100% | {'unrelated': 3} |
