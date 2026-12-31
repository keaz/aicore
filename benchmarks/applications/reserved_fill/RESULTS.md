# Paired measurements

Each row summarizes 24 release samples. The first side in each pair alternates. Times are in milliseconds. CPU is the median of user plus kernel time for each process. The range shows the fastest and slowest CPU times. RSS is the median peak in MiB. Allocations and copy-on-write detaches come from separate counted runs.

[Samples](pairs.csv) · [Programs, arguments and counts](counts.csv) · [Build details](run.json)

| Case | Side | User | Kernel | CPU | Range | Elapsed | RSS | Allocations | Detaches |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| preone-block | A | 6.444 | 4.409 | 10.818 | 10.376–13.006 | 14.448 | 32.062 | 2 | 0 |
| preone-block | B | 3.809 | 4.553 | 8.418 | 7.764–12.502 | 11.543 | 32.062 | 3 | 0 |
| preone-eight | A | 6.367 | 4.207 | 10.661 | 9.605–12.091 | 13.631 | 32.062 | 2 | 0 |
| preone-eight | B | 4.982 | 4.489 | 9.572 | 8.551–10.418 | 12.474 | 32.062 | 2 | 0 |
| pretwo-block | A | 8.082 | 7.324 | 15.251 | 13.140–20.103 | 19.887 | 62.594 | 3 | 1 |
| pretwo-block | B | 5.600 | 7.774 | 13.285 | 11.600–20.513 | 17.085 | 62.609 | 4 | 1 |
| pretwo-eight | A | 7.832 | 7.622 | 15.467 | 14.338–17.149 | 19.231 | 62.594 | 3 | 1 |
| pretwo-eight | B | 6.620 | 7.504 | 14.259 | 12.761–16.858 | 16.877 | 62.609 | 3 | 1 |
| one-block | A | 6.195 | 4.388 | 10.620 | 9.883–11.490 | 13.164 | 33.172 | 2 | 0 |
| one-block | B | 3.741 | 4.376 | 8.034 | 7.485–9.314 | 10.912 | 33.188 | 3 | 0 |
| one-eight | A | 6.338 | 4.638 | 10.922 | 10.458–13.840 | 14.085 | 33.172 | 2 | 0 |
| one-eight | B | 5.092 | 4.780 | 9.964 | 8.611–11.557 | 13.291 | 33.188 | 2 | 0 |
| two-block | A | 8.335 | 7.543 | 15.912 | 13.840–18.268 | 19.415 | 63.719 | 3 | 1 |
| two-block | B | 5.617 | 7.516 | 13.194 | 12.537–15.774 | 17.288 | 63.734 | 4 | 1 |
| two-eight | A | 8.348 | 8.879 | 17.329 | 14.508–26.909 | 20.880 | 63.719 | 3 | 1 |
| two-eight | B | 7.027 | 8.973 | 16.038 | 13.152–21.789 | 18.744 | 63.734 | 3 | 1 |
| fill-block | A | 7.154 | 4.368 | 11.758 | 10.335–14.912 | 15.465 | 32.094 | 7 | 0 |
| fill-block | B | 5.226 | 4.762 | 10.005 | 9.031–11.590 | 12.504 | 32.094 | 8 | 0 |
| phases-preone-block | A | 92.920 | 5.462 | 98.380 | 80.362–121.951 | 106.982 | 32.109 | 22 | 0 |
| phases-preone-block | B | 56.401 | 5.662 | 61.972 | 60.225–65.200 | 66.730 | 32.141 | 38 | 0 |
| phases-pretwo-block | A | 100.826 | 9.911 | 111.938 | 99.840–146.663 | 127.465 | 62.656 | 38 | 16 |
| phases-pretwo-block | B | 73.614 | 9.339 | 82.162 | 78.603–89.550 | 96.692 | 62.688 | 54 | 16 |
| scattered-65535-block | A | 1.525 | 1.812 | 3.312 | 2.907–4.434 | 6.035 | 2.078 | 7 | 0 |
| scattered-65535-block | B | 1.524 | 1.629 | 3.116 | 2.858–3.971 | 6.078 | 2.078 | 8 | 0 |
| scattered-65536-block | A | 1.544 | 1.719 | 3.249 | 2.895–4.081 | 6.706 | 2.078 | 7 | 0 |
| scattered-65536-block | B | 1.514 | 1.760 | 3.311 | 2.752–3.834 | 7.415 | 2.078 | 8 | 0 |
| scattered-65537-block | A | 1.558 | 1.659 | 3.200 | 2.914–3.718 | 5.500 | 2.078 | 7 | 0 |
| scattered-65537-block | B | 1.496 | 1.782 | 3.280 | 2.860–3.846 | 6.141 | 2.078 | 8 | 0 |
| scattered-4000000-block | A | 12.682 | 4.390 | 17.062 | 16.329–18.588 | 21.788 | 32.094 | 7 | 0 |
| scattered-4000000-block | B | 10.233 | 4.447 | 14.563 | 13.100–17.008 | 17.987 | 32.094 | 8 | 0 |
| fill-eight | A | 6.737 | 4.421 | 11.200 | 10.445–13.651 | 15.374 | 32.094 | 7 | 0 |
| fill-eight | B | 6.341 | 4.538 | 10.893 | 9.955–12.145 | 15.940 | 32.094 | 7 | 0 |
| phases-preone-eight | A | 75.948 | 5.184 | 81.470 | 62.761–107.013 | 82.730 | 32.109 | 22 | 0 |
| phases-preone-eight | B | 60.401 | 4.417 | 67.757 | 50.635–81.668 | 71.171 | 32.109 | 22 | 0 |
| phases-pretwo-eight | A | 76.742 | 5.739 | 83.388 | 69.792–121.545 | 84.991 | 62.656 | 38 | 16 |
| phases-pretwo-eight | B | 66.719 | 6.144 | 73.452 | 64.154–110.945 | 75.293 | 62.656 | 38 | 16 |
| scattered-65535-eight | A | 0.912 | 0.765 | 1.678 | 1.497–2.134 | 2.272 | 2.078 | 7 | 0 |
| scattered-65535-eight | B | 0.918 | 0.803 | 1.738 | 1.439–2.427 | 2.349 | 2.078 | 7 | 0 |
| scattered-65536-eight | A | 0.883 | 0.738 | 1.639 | 1.407–1.861 | 2.178 | 2.078 | 7 | 0 |
| scattered-65536-eight | B | 0.839 | 0.709 | 1.555 | 1.385–1.823 | 2.120 | 2.078 | 7 | 0 |
| scattered-65537-eight | A | 0.904 | 0.732 | 1.649 | 1.439–1.965 | 2.217 | 2.078 | 7 | 0 |
| scattered-65537-eight | B | 0.874 | 0.743 | 1.623 | 1.406–1.849 | 2.185 | 2.078 | 7 | 0 |
| scattered-4000000-eight | A | 7.981 | 2.611 | 10.599 | 10.227–11.694 | 11.764 | 32.094 | 7 | 0 |
| scattered-4000000-eight | B | 5.968 | 2.544 | 8.517 | 8.162–9.792 | 9.588 | 32.094 | 7 | 0 |

## Time within a process

Each measurement sums 16 passes on a millisecond clock. The table shows the median divided by the pass count. A zero is below the clock’s resolution.

| Case | Side | Reserve | Fill | First write |
| --- | --- | ---: | ---: | ---: |
| phases-preone-block | A | 0.000 | 6.156 | 0.000 |
| phases-preone-block | B | 0.000 | 3.750 | 0.000 |
| phases-pretwo-block | A | 0.000 | 6.156 | 1.531 |
| phases-pretwo-block | B | 0.000 | 4.000 | 1.500 |
| phases-preone-eight | A | 0.000 | 4.938 | 0.000 |
| phases-preone-eight | B | 0.000 | 4.156 | 0.000 |
| phases-pretwo-eight | A | 0.000 | 4.188 | 0.844 |
| phases-pretwo-eight | B | 0.000 | 3.531 | 0.906 |
