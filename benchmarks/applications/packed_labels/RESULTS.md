# Paired measurements

Each row summarizes 24 release samples. The first side in each pair alternates. Times are in milliseconds. CPU is the median of user plus kernel time for each process. The range shows the fastest and slowest CPU times. RSS is the median peak in MiB. Allocations and copy-on-write detaches come from separate counted runs.

[Samples](pairs.csv) · [Programs, arguments and counts](counts.csv) · [Build details](run.json)

| Case | Side | User | Kernel | CPU | Range | Elapsed | RSS | Allocations | Detaches |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| short-store | A | 10.540 | 2.863 | 13.412 | 12.768–14.090 | 14.680 | 28.781 | 500,006 | 0 |
| short-store | B | 11.419 | 1.648 | 13.190 | 12.848–13.742 | 14.230 | 11.375 | 501,961 | 0 |
| short-scan | A | 11.508 | 3.052 | 14.518 | 13.720–17.248 | 15.867 | 28.781 | 500,006 | 0 |
| short-scan | B | 16.214 | 1.821 | 18.027 | 17.640–18.865 | 19.244 | 11.375 | 1,001,961 | 0 |
| short-random | A | 18.470 | 3.312 | 22.224 | 19.919–24.625 | 23.741 | 28.781 | 500,006 | 0 |
| short-random | B | 25.820 | 1.796 | 28.032 | 23.056–33.186 | 29.396 | 11.375 | 1,001,961 | 0 |
| mixed-store | A | 14.662 | 4.044 | 18.854 | 17.187–29.984 | 20.421 | 40.312 | 500,007 | 0 |
| mixed-store | B | 16.680 | 2.501 | 19.182 | 18.575–24.263 | 20.405 | 20.906 | 501,962 | 0 |
| mixed-scan | A | 16.509 | 4.845 | 21.286 | 18.740–34.296 | 22.748 | 40.312 | 500,007 | 0 |
| mixed-scan | B | 27.602 | 2.906 | 30.509 | 27.361–45.182 | 31.881 | 20.906 | 1,001,962 | 0 |
| mixed-random | A | 22.799 | 3.602 | 26.262 | 25.558–30.346 | 27.763 | 40.312 | 500,007 | 0 |
| mixed-random | B | 47.076 | 2.525 | 50.090 | 46.307–53.006 | 51.099 | 20.906 | 1,001,962 | 0 |

## Time within a process

Each measurement sums 1 pass on a millisecond clock. The table shows the median divided by the pass count. A zero is below the clock’s resolution.

| Case | Side | Build | Read |
| --- | --- | ---: | ---: |
| short-store | A | 9.000 | 3.000 |
| short-store | B | 11.000 | 0.000 |
| short-scan | A | 9.000 | 1.000 |
| short-scan | B | 11.000 | 5.000 |
| short-random | A | 9.000 | 9.000 |
| short-random | B | 11.000 | 15.000 |
| mixed-store | A | 13.000 | 4.000 |
| mixed-store | B | 17.000 | 1.000 |
| mixed-scan | A | 14.000 | 2.000 |
| mixed-scan | B | 18.000 | 10.000 |
| mixed-random | A | 13.000 | 9.000 |
| mixed-random | B | 17.000 | 31.500 |
