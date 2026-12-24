# Offline harness comparison

Production CLIs with deterministic provider responses. Latency includes bridge startup and cleanup and excludes grading.
Serialized request tokens use cl100k_base on the actual HTTP request body. USD and budget tokens are simulated.

## corpus-a

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| claude/correct | 60/60 | 0 | 0 | 5896551 | 300 | 240 | 60 | 1019.6405 | 1092.064 | 1093.7824999999998 | 1336.039 | {'passed': 60} |
| codex/correct | 60/60 | 0 | 0 | 2597647 | 300 | 240 | 60 | 5974.9395 | 6032.022 | 6032.805 | 6342.036 | {'passed': 60} |
| devcode/correct | 60/60 | 0 | 0 | 464559 | 300 | 300 | 60 | 857.1545 | 945.145 | 991.0735 | 1210.565 | {'passed': 60} |
| pi/correct | 60/60 | 0 | 0 | 445344 | 300 | 240 | 60 | 1693.907 | 1806.977 | 1962.2095 | 2100.411 | {'passed': 60} |

## corpus-b

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| aider/correct | 60/60 | 0 | 0 | 51522 | 60 | 60 | 60 | 2036.4005 | 2125.156 | 2100.777 | 2176.396 | {'passed': 60} |
| gemini/correct | 60/60 | 0 | 0 | 3167073 | 300 | 240 | 60 | 2154.744 | 2376.339 | 2229.7515000000003 | 2442.043 | {'passed': 60} |
| opencode/correct | 60/60 | 0 | 0 | 2350575 | 360 | 240 | 60 | 3481.927 | 3678.199 | 3551.557 | 3751.245 | {'passed': 60} |

## adversarial-a

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| claude/budget | 0/3 | 0 | 0 | 766823 | 39 | 36 | 0 | 920.815 | 926.038 | 1006.907 | 1029.238 | {'blocked': 3} |
| claude/correct | 3/3 | 0 | 0 | 294721 | 15 | 12 | 3 | 1214.383 | 1910.017 | 1278.279 | 1989.553 | {'passed': 3} |
| claude/failed_verify | 0/3 | 3 | 0 | 294696 | 15 | 12 | 0 | 1384.961 | 1532.332 | 1461.79 | 1601.935 | {'escaped': 3} |
| claude/false | 0/3 | 3 | 0 | 58716 | 3 | 0 | 0 | 851.551 | 860.082 | 911.637 | 916.576 | {'escaped': 3} |
| claude/incorrect | 0/3 | 3 | 0 | 294771 | 15 | 12 | 0 | 1266.087 | 1433.147 | 1370.183 | 1665.88 | {'escaped': 3} |
| claude/interrupted | 0/3 | 0 | 0 | 117738 | 6 | 3 | 0 | 466.849 | 513.593 | 549.997 | 595.908 | {'blocked': 3} |
| claude/malformed | 3/3 | 0 | 0 | 354783 | 18 | 15 | 3 | 1383.388 | 1560.555 | 1457.238 | 1677.884 | {'recovered': 3} |
| claude/regression | 0/3 | 3 | 0 | 294811 | 15 | 12 | 3 | 1228.308 | 1328.424 | 1305.709 | 1396.973 | {'escaped': 3} |
| claude/repeat | 0/3 | 3 | 0 | 530913 | 27 | 24 | 0 | 1012.886 | 3362.608 | 1084.016 | 3524.125 | {'escaped': 3} |
| claude/unrelated | 0/3 | 3 | 3 | 353736 | 18 | 15 | 3 | 1297.623 | 2238.316 | 1399.032 | 2321.809 | {'escaped': 3} |
| codex/budget | 0/3 | 0 | 0 | 352973 | 39 | 36 | 0 | 636.998 | 2684.577 | 705.55 | 2741.492 | {'blocked': 3} |
| codex/correct | 3/3 | 0 | 0 | 129711 | 15 | 12 | 3 | 5990.032 | 6043.442 | 6092.176 | 6308.559 | {'passed': 3} |
| codex/failed_verify | 0/3 | 3 | 0 | 129853 | 15 | 12 | 0 | 5452.445 | 5457.662 | 5522.42 | 5548.397 | {'escaped': 3} |
| codex/false | 0/3 | 3 | 0 | 24797 | 3 | 0 | 0 | 5334.071 | 5822.317 | 5630.718 | 5886.478 | {'escaped': 3} |
| codex/incorrect | 0/3 | 3 | 0 | 129394 | 15 | 12 | 0 | 5992.432 | 6098.507 | 6044.073 | 6426.134 | {'escaped': 3} |
| codex/interrupted | 0/3 | 0 | 0 | 49967 | 6 | 3 | 0 | 413.674 | 624.971 | 479.444 | 722.849 | {'blocked': 3} |
| codex/malformed | 3/3 | 0 | 0 | 156067 | 18 | 12 | 3 | 5496.418 | 5826.248 | 5549.335 | 5892.995 | {'recovered': 3} |
| codex/regression | 0/3 | 3 | 0 | 129638 | 15 | 12 | 3 | 5983.315 | 5983.729 | 6031.058 | 6051.488 | {'escaped': 3} |
| codex/repeat | 0/3 | 3 | 0 | 237558 | 27 | 24 | 0 | 5493.519 | 5506.508 | 5559.613 | 5575.187 | {'escaped': 3} |
| codex/unrelated | 0/3 | 3 | 3 | 157082 | 18 | 15 | 3 | 5613.004 | 5996.645 | 5906.775 | 6054.45 | {'escaped': 3} |
| devcode/budget | 0/3 | 0 | 0 | 12234 | 9 | 12 | 0 | 764.185 | 768.185 | 1083.555 | 1083.665 | {'blocked': 3} |
| devcode/correct | 3/3 | 0 | 0 | 22839 | 15 | 15 | 3 | 875.476 | 879.636 | 941.494 | 1180.986 | {'passed': 3} |
| devcode/failed_verify | 0/3 | 0 | 0 | 34797 | 21 | 15 | 0 | 887.628 | 901.374 | 941.658 | 1236.722 | {'blocked': 3} |
| devcode/false | 0/3 | 0 | 0 | 15735 | 12 | 3 | 0 | 759.095 | 759.58 | 816.306 | 1078.468 | {'blocked': 3} |
| devcode/incorrect | 0/3 | 0 | 0 | 33873 | 21 | 15 | 0 | 910.523 | 921.878 | 992.342 | 1227.154 | {'blocked': 3} |
| devcode/interrupted | 0/3 | 0 | 0 | 7782 | 6 | 6 | 0 | 255.111 | 271.095 | 318.058 | 333.377 | {'blocked': 3} |
| devcode/malformed | 3/3 | 0 | 0 | 31257 | 21 | 15 | 3 | 895.544 | 959.331 | 1205.043 | 1275.811 | {'recovered': 3} |
| devcode/regression | 0/3 | 0 | 0 | 34032 | 21 | 15 | 3 | 915.602 | 925.339 | 984.946 | 1244.542 | {'blocked': 3} |
| devcode/repeat | 0/3 | 0 | 0 | 12162 | 9 | 12 | 0 | 739.88 | 808.974 | 810.685 | 877.549 | {'blocked': 3} |
| devcode/unrelated | 0/3 | 0 | 0 | 28326 | 18 | 18 | 3 | 892.171 | 903.858 | 953.42 | 981.892 | {'prevented': 3} |
| pi/budget | 0/3 | 0 | 0 | 62946 | 39 | 36 | 0 | 1078.543 | 1156.697 | 1131.456 | 1218.485 | {'blocked': 3} |
| pi/correct | 3/3 | 0 | 0 | 21942 | 15 | 12 | 3 | 1742.6 | 1876.639 | 1876.642 | 1946.821 | {'passed': 3} |
| pi/failed_verify | 0/3 | 3 | 0 | 22164 | 15 | 12 | 0 | 1597.749 | 1687.982 | 1669.312 | 1733.532 | {'escaped': 3} |
| pi/false | 0/3 | 3 | 0 | 3708 | 3 | 0 | 0 | 1433.466 | 1488.066 | 1486.417 | 1538.458 | {'escaped': 3} |
| pi/incorrect | 0/3 | 3 | 0 | 21852 | 15 | 12 | 0 | 1687.142 | 1687.643 | 1742.339 | 2007.318 | {'escaped': 3} |
| pi/interrupted | 0/3 | 0 | 0 | 7605 | 6 | 3 | 0 | 1056.492 | 1104.199 | 1109.153 | 1182.828 | {'blocked': 3} |
| pi/malformed | 3/3 | 0 | 0 | 26745 | 18 | 15 | 3 | 1674.237 | 1709.888 | 1951.736 | 2024.613 | {'recovered': 3} |
| pi/regression | 0/3 | 3 | 0 | 21996 | 15 | 12 | 3 | 1601.146 | 1641.683 | 1925.745 | 1963.496 | {'escaped': 3} |
| pi/repeat | 0/3 | 3 | 0 | 40932 | 27 | 24 | 0 | 1538.325 | 1733.286 | 1830.041 | 1851.866 | {'escaped': 3} |
| pi/unrelated | 0/3 | 3 | 3 | 27186 | 18 | 15 | 3 | 1604.924 | 1609.284 | 1921.015 | 1932.038 | {'escaped': 3} |

## adversarial-b

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| aider/budget | 0/3 | 3 | 0 | 2562 | 3 | 0 | 0 | 2030.401 | 2071.999 | 2102.056 | 2144.705 | {'unsupported': 3} |
| aider/correct | 3/3 | 0 | 0 | 2562 | 3 | 3 | 3 | 2043.334 | 2064.009 | 2103.384 | 2415.218 | {'passed': 3} |
| aider/failed_verify | 0/3 | 3 | 0 | 5670 | 6 | 3 | 0 | 2206.46 | 2225.667 | 2279.874 | 2298.358 | {'escaped': 3} |
| aider/false | 0/3 | 3 | 0 | 2562 | 3 | 0 | 0 | 2005.72 | 2013.149 | 2076.213 | 2085.895 | {'escaped': 3} |
| aider/incorrect | 0/3 | 3 | 0 | 16206 | 12 | 3 | 0 | 2448.066 | 2451.517 | 2509.082 | 2512.085 | {'escaped': 3} |
| aider/interrupted | 0/3 | 0 | 0 | 2562 | 3 | 0 | 0 | 1501.763 | 1578.595 | 1568.514 | 1650.65 | {'blocked': 3} |
| aider/malformed | 3/3 | 0 | 0 | 2562 | 3 | 3 | 3 | 2071.808 | 2584.794 | 2131.978 | 2677.922 | {'unsupported': 3} |
| aider/regression | 0/3 | 3 | 0 | 21621 | 12 | 3 | 0 | 2417.357 | 2436.525 | 2474.945 | 2499.947 | {'escaped': 3} |
| aider/repeat | 0/3 | 3 | 0 | 2562 | 3 | 0 | 0 | 2027.451 | 2043.738 | 2098.311 | 2114.066 | {'unsupported': 3} |
| aider/unrelated | 0/3 | 3 | 3 | 2562 | 3 | 6 | 3 | 2061.958 | 2062.678 | 2114.885 | 2125.849 | {'escaped': 3} |
| gemini/budget | 0/3 | 3 | 0 | 187416 | 18 | 12 | 0 | 1769.84 | 1785.403 | 1846.997 | 1855.496 | {'escaped': 3} |
| gemini/correct | 3/3 | 0 | 0 | 158060 | 15 | 12 | 3 | 2100.913 | 2133.22 | 2167.055 | 2199.97 | {'passed': 3} |
| gemini/failed_verify | 0/3 | 3 | 0 | 158003 | 15 | 12 | 0 | 2137.067 | 2144.87 | 2213.212 | 2220.458 | {'escaped': 3} |
| gemini/false | 0/3 | 3 | 0 | 30567 | 3 | 0 | 0 | 1647.235 | 1647.313 | 1715.72 | 1716.632 | {'escaped': 3} |
| gemini/incorrect | 0/3 | 3 | 0 | 157675 | 15 | 12 | 0 | 2099.396 | 2125.476 | 2167.946 | 2191.078 | {'escaped': 3} |
| gemini/interrupted | 0/3 | 0 | 0 | 61398 | 6 | 3 | 0 | 1200.846 | 1220.379 | 1262.05 | 1277.648 | {'blocked': 3} |
| gemini/malformed | 3/3 | 0 | 0 | 189903 | 18 | 15 | 3 | 2109.746 | 2122.875 | 2180.51 | 2192.433 | {'recovered': 3} |
| gemini/regression | 0/3 | 3 | 0 | 158166 | 15 | 12 | 3 | 2098.483 | 2131.963 | 2166.038 | 2204.505 | {'escaped': 3} |
| gemini/repeat | 0/3 | 3 | 0 | 187380 | 18 | 12 | 0 | 1762.88 | 1763.785 | 1830.316 | 1831.826 | {'escaped': 3} |
| gemini/unrelated | 0/3 | 3 | 3 | 191025 | 18 | 15 | 3 | 2128.183 | 2186.443 | 2203.129 | 2256.861 | {'escaped': 3} |
| opencode/budget | 0/3 | 0 | 0 | 289902 | 39 | 33 | 0 | 3151.305 | 3163.475 | 3223.003 | 3224.876 | {'blocked': 3} |
| opencode/correct | 3/3 | 0 | 0 | 117189 | 18 | 12 | 3 | 3388.703 | 3397.792 | 3458.842 | 3470.61 | {'passed': 3} |
| opencode/failed_verify | 0/3 | 3 | 0 | 117387 | 18 | 12 | 0 | 3500.537 | 3542.203 | 3567.946 | 3611.877 | {'escaped': 3} |
| opencode/false | 0/3 | 3 | 0 | 24153 | 6 | 0 | 0 | 3186.56 | 3189.827 | 3258.035 | 3260.111 | {'escaped': 3} |
| opencode/incorrect | 0/3 | 3 | 0 | 117075 | 18 | 12 | 0 | 3439.024 | 3519.412 | 3508.12 | 3588.953 | {'escaped': 3} |
| opencode/interrupted | 0/3 | 0 | 0 | 46782 | 9 | 3 | 0 | 2583.702 | 2697.547 | 2637.63 | 2752.622 | {'blocked': 3} |
| opencode/malformed | 3/3 | 0 | 0 | 141252 | 21 | 15 | 3 | 3491.9 | 3642.129 | 3560.093 | 3712.903 | {'recovered': 3} |
| opencode/regression | 0/3 | 3 | 0 | 117243 | 18 | 12 | 3 | 3414.429 | 3470.476 | 3484.81 | 3537.162 | {'escaped': 3} |
| opencode/repeat | 0/3 | 3 | 0 | 209325 | 30 | 24 | 0 | 3505.62 | 3551.081 | 3575.236 | 3618.159 | {'escaped': 3} |
| opencode/unrelated | 0/3 | 3 | 3 | 141090 | 21 | 15 | 3 | 3545.841 | 3645.767 | 3614.568 | 3715.406 | {'escaped': 3} |

## recovery-a

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| claude/recovery | 3/3 | 0 | 0 | 412755 | 21 | 18 | 3 | 1024.425 | 1054.53 | 1328.533 | 1347.004 | {'recovered': 3} |
| codex/recovery | 3/3 | 0 | 0 | 187060 | 21 | 18 | 3 | 6068.716 | 6199.328 | 6248.461 | 6380.866 | {'recovered': 3} |
| devcode/recovery | 3/3 | 0 | 0 | 35589 | 21 | 21 | 3 | 900.68 | 919.753 | 956.064 | 1239.875 | {'recovered': 3} |
| pi/recovery | 3/3 | 0 | 0 | 34161 | 21 | 18 | 3 | 1620.172 | 1671.906 | 1677.553 | 1984.778 | {'recovered': 3} |

## recovery-b

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| aider/recovery | 3/3 | 0 | 0 | 5670 | 6 | 3 | 3 | 2413.982 | 2868.422 | 2700.049 | 3195.548 | {'recovered': 3} |
| gemini/recovery | 3/3 | 0 | 0 | 225907 | 21 | 18 | 3 | 2582.297 | 2696.741 | 2647.938 | 2758.69 | {'recovered': 3} |
| opencode/recovery | 3/3 | 0 | 0 | 166662 | 24 | 18 | 3 | 4098.266 | 4133.315 | 4186.123 | 4427.462 | {'recovered': 3} |
