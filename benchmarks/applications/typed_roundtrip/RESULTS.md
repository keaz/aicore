# Paired measurements

Each row summarizes 24 release samples. The first side in each pair alternates. Times are in milliseconds. CPU is the median of user plus kernel time for each process. The range shows the fastest and slowest CPU times. RSS is the median peak in MiB. Allocations and copy-on-write detaches come from separate counted runs.

[Samples](pairs.csv) · [Programs, arguments and counts](counts.csv) · [Build details](run.json)

| Case | Side | User | Kernel | CPU | Range | Elapsed | RSS | Allocations | Detaches |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| encode-parse | A | 13.015 | 1.679 | 14.654 | 11.658–18.328 | 15.957 | 1.844 | 3,103 | 0 |
| encode-parse | B | 7.625 | 1.579 | 9.120 | 7.204–12.199 | 10.448 | 1.797 | 712 | 0 |
| decode-marker | A | 16.207 | 2.066 | 18.319 | 15.094–19.475 | 20.102 | 1.938 | 300,714 | 0 |
| decode-marker | B | 16.026 | 1.952 | 17.994 | 15.231–19.022 | 19.546 | 1.938 | 300,714 | 0 |
| roundtrip-20-marker | A | 37.449 | 2.114 | 39.551 | 37.849–42.431 | 41.578 | 1.781 | 324,046 | 0 |
| roundtrip-20-marker | B | 37.542 | 2.377 | 39.760 | 38.617–45.463 | 43.407 | 1.781 | 324,046 | 0 |
| roundtrip-200-marker | A | 35.517 | 2.390 | 37.934 | 35.125–40.842 | 42.792 | 1.969 | 303,702 | 0 |
| roundtrip-200-marker | B | 35.917 | 2.450 | 38.401 | 36.365–41.523 | 43.449 | 2.000 | 303,706 | 0 |
| roundtrip-2000-marker | A | 35.873 | 2.902 | 38.815 | 36.391–41.484 | 43.538 | 4.484 | 304,456 | 0 |
| roundtrip-2000-marker | B | 35.599 | 2.866 | 38.892 | 36.767–40.720 | 45.486 | 4.477 | 304,456 | 0 |
| decode-reuse | A | 16.495 | 2.189 | 18.807 | 17.670–20.192 | 22.172 | 1.938 | 300,714 | 0 |
| decode-reuse | B | 23.927 | 2.310 | 26.481 | 24.091–27.554 | 29.587 | 1.938 | 360,715 | 0 |
| roundtrip-20-reuse | A | 37.294 | 2.538 | 40.058 | 37.525–41.357 | 42.594 | 1.781 | 324,046 | 0 |
| roundtrip-20-reuse | B | 45.547 | 2.373 | 47.870 | 45.884–50.611 | 52.928 | 1.766 | 384,047 | 0 |
| roundtrip-200-reuse | A | 35.444 | 2.316 | 37.857 | 35.937–42.021 | 41.526 | 1.969 | 303,702 | 0 |
| roundtrip-200-reuse | B | 43.085 | 2.436 | 45.397 | 43.822–48.283 | 49.745 | 2.000 | 363,707 | 0 |
| roundtrip-2000-reuse | A | 35.523 | 2.358 | 37.758 | 36.090–39.405 | 41.081 | 4.164 | 304,456 | 0 |
| roundtrip-2000-reuse | B | 42.755 | 2.543 | 45.656 | 43.210–46.607 | 48.505 | 4.398 | 364,457 | 0 |
| harness | A | 35.623 | 2.309 | 38.120 | 36.609–40.162 | 42.343 | 1.969 | 303,702 | 0 |
| harness | B | 35.142 | 2.361 | 37.453 | 36.052–39.603 | 40.840 | 2.000 | 303,704 | 0 |
