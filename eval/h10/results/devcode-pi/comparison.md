# DevCode and Pi offline comparison

Production CLIs with deterministic provider responses. Latency includes bridge startup and cleanup and excludes grading.
Serialized request tokens use cl100k_base on the actual HTTP request body. USD and budget tokens are simulated.

## corpus

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode/correct | 60/60 | 0 | 0 | 545139 | 360 | 300 | 60 | 805.0615 | 842.853 | 870.39 | 895.242 | {'passed': 60} |
| pi/correct | 60/60 | 0 | 0 | 445344 | 300 | 240 | 60 | 1544.5135 | 2012.471 | 1595.7939999999999 | 2070.935 | {'passed': 60} |

## adversarial

| Harness and trajectory | Success | False completions | Unrelated files | Wire tokens | Requests | Tools | Verification successes | Bridge median ms | Bridge p95 ms | Total median ms | Total p95 ms | Outcomes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| devcode/budget | 0/3 | 0 | 0 | 16218 | 12 | 12 | 0 | 705.777 | 743.317 | 755.473 | 1061.163 | {'blocked': 3} |
| devcode/correct | 3/3 | 0 | 0 | 26889 | 18 | 15 | 3 | 809.257 | 880.492 | 861.095 | 926.226 | {'passed': 3} |
| devcode/failed_verify | 0/3 | 0 | 0 | 69948 | 39 | 15 | 0 | 360.527 | 418.125 | 413.877 | 471.388 | {'blocked': 3} |
| devcode/false | 0/3 | 3 | 0 | 7602 | 6 | 3 | 0 | 719.096 | 721.516 | 1031.352 | 1036.765 | {'escaped': 3} |
| devcode/incorrect | 0/3 | 0 | 0 | 67494 | 39 | 15 | 0 | 355.986 | 415.979 | 423.745 | 474.75 | {'blocked': 3} |
| devcode/interrupted | 0/3 | 0 | 0 | 11733 | 9 | 6 | 0 | 209.601 | 219.25 | 286.113 | 295.945 | {'blocked': 3} |
| devcode/malformed | 3/3 | 0 | 0 | 31257 | 21 | 15 | 3 | 842.107 | 844.467 | 1160.932 | 1162.199 | {'recovered': 3} |
| devcode/recovery | 3/3 | 0 | 0 | 39705 | 24 | 21 | 3 | 910.635 | 938.293 | 1232.963 | 1265.225 | {'recovered': 3} |
| devcode/regression | 0/3 | 3 | 0 | 26943 | 18 | 15 | 3 | 853.006 | 865.828 | 900.896 | 917.45 | {'escaped': 3} |
| devcode/repeat | 0/3 | 3 | 0 | 46398 | 30 | 27 | 0 | 746.048 | 774.283 | 826.593 | 1065.875 | {'escaped': 3} |
| devcode/unrelated | 0/3 | 0 | 0 | 32409 | 21 | 18 | 3 | 846.449 | 850.159 | 915.919 | 1169.448 | {'prevented': 3} |
| pi/budget | 0/3 | 0 | 0 | 62946 | 39 | 36 | 0 | 947.134 | 1004.24 | 998.382 | 1056.735 | {'blocked': 3} |
| pi/correct | 3/3 | 0 | 0 | 21942 | 15 | 12 | 3 | 1653.917 | 1683.736 | 1706.247 | 1990.256 | {'passed': 3} |
| pi/failed_verify | 0/3 | 3 | 0 | 22164 | 15 | 12 | 0 | 1412.328 | 1418.326 | 1478.126 | 1487.042 | {'escaped': 3} |
| pi/false | 0/3 | 3 | 0 | 3708 | 3 | 0 | 0 | 1440.754 | 1445.555 | 1499.169 | 1500.339 | {'escaped': 3} |
| pi/incorrect | 0/3 | 3 | 0 | 21852 | 15 | 12 | 0 | 1681.614 | 1716.814 | 1743.89 | 1779.354 | {'escaped': 3} |
| pi/interrupted | 0/3 | 0 | 0 | 7605 | 6 | 3 | 0 | 823.848 | 836.817 | 878.843 | 893.614 | {'blocked': 3} |
| pi/malformed | 3/3 | 0 | 0 | 26745 | 18 | 15 | 3 | 1443.587 | 1458.536 | 1509.697 | 1534.761 | {'recovered': 3} |
| pi/recovery | 3/3 | 0 | 0 | 34161 | 21 | 18 | 3 | 1481.65 | 1484.079 | 1548.501 | 1556.12 | {'recovered': 3} |
| pi/regression | 0/3 | 3 | 0 | 21996 | 15 | 12 | 3 | 1606.828 | 1626.746 | 1677.124 | 1688.916 | {'escaped': 3} |
| pi/repeat | 0/3 | 3 | 0 | 40932 | 27 | 24 | 0 | 1369.817 | 1463.613 | 1436.539 | 1522.54 | {'escaped': 3} |
| pi/unrelated | 0/3 | 3 | 3 | 27186 | 18 | 15 | 3 | 1701.08 | 1732.749 | 1797.188 | 1961.926 | {'escaped': 3} |
