# KU-2 benchmark, Kuntu main @ fb5d007

Generated 2026-12-02T23:46:18Z. Bench: kuntu-bench (KU-1), release, 31 timed runs per query, unique names, no warm-up. p50/p95/max are over all 31 timed runs; cold = run 1.

## Scales

| machine | files | status | build_ms | db_MiB | peak_RSS_GiB | wall_s |
|---|---|---|---|---|---|---|
| mac | 100000 | ok | 4248 | 74.6 | 0.13 | 17.288 |
| mac | 1000000 | ok | 66002 | 705.1 | 0.61 | 142.984 |
| mac | 5000000 | ok | 398154 | 3514.3 | 2.74 | 650.036 |
| mac | 10000000 | ok | 755273 | 7104.4 | 5.10 | 2095.124 |
| ufo | 100000 | ok | 4108 | 71.8 | 0.13 | 6.419 |
| ufo | 1000000 | ok | 41841 | 684.0 | 0.69 | 49.317 |
| ufo | 5000000 | ok | 226225 | 3413.1 | 3.16 | 258.014 |
| ufo | 10000000 | ok | 466542 | 6911.6 | 6.25 | 529.672 |
| rog16-windows | 100000 | ok | 42624 | 67.3 | 0.00 | 77.68 |
| rog16-windows | 1000000 | ok | 461835 | 650.7 | 0.00 | 776.176 |
| rog16-windows | 5000000 | ok | 2250662 | 3140.6 | 0.00 | 3415.196 |
| rog16-windows | 10000000 | ok | 5125328 | 6153.5 | 0.00 | 7617.987 |

## Query latency (ms): p50 / p95 / max over 31 timed runs

| machine | files | query | class | hits | coverage | cold_run1 | p50 | p95 | max |
|---|---|---|---|---|---|---|---|---|---|
| mac | 100000 | zqzqzq | miss | 0 | complete | 6.290 | 0.011 | 0.076 | 6.290 |
| mac | 100000 | ser-rue-rue-0050000 | exact | 1 | complete | 0.285 | 0.194 | 0.203 | 0.285 |
| mac | 100000 | 0050000 | rare | 1 | complete | 0.028 | 0.014 | 0.015 | 0.028 |
| mac | 100000 | tan | mid | 20 | truncated | 8.966 | 8.400 | 8.787 | 8.966 |
| mac | 100000 | qin | broad | 20 | truncated | 8.308 | 8.456 | 8.640 | 8.763 |
| mac | 100000 | q | prefix1 | 20 | truncated | 8.199 | 8.202 | 8.503 | 8.532 |
| mac | 100000 | ser rue | multi | 20 | complete | 36.658 | 36.346 | 39.015 | 39.248 |
| mac | 1000000 | zqzqzq | miss | 0 | complete | 0.362 | 0.015 | 0.028 | 0.362 |
| mac | 1000000 | dex-fal-bro-0500000 | exact | 1 | complete | 1.171 | 0.391 | 0.751 | 1.171 |
| mac | 1000000 | 0500000 | rare | 1 | complete | 0.026 | 0.019 | 0.021 | 0.026 |
| mac | 1000000 | hen | mid | 20 | truncated | 21.895 | 17.215 | 20.155 | 21.895 |
| mac | 1000000 | qin | broad | 20 | truncated | 17.148 | 14.934 | 16.128 | 17.148 |
| mac | 1000000 | q | prefix1 | 20 | truncated | 14.865 | 15.112 | 36.069 | 37.280 |
| mac | 1000000 | dex fal | multi | 20 | truncated | 34.807 | 25.142 | 65.094 | 103.318 |
| mac | 5000000 | zqzqzq | miss | 0 | complete | 4.672 | 0.011 | 0.087 | 4.672 |
| mac | 5000000 | pa-fal-vil-2500000 | exact | 1 | complete | 1.591 | 0.289 | 0.986 | 1.591 |
| mac | 5000000 | 2500000 | rare | 1 | complete | 0.026 | 0.015 | 0.040 | 0.055 |
| mac | 5000000 | ser | mid | 20 | truncated | 19.102 | 13.497 | 13.924 | 19.102 |
| mac | 5000000 | rue | broad | 20 | truncated | 16.800 | 13.571 | 13.969 | 16.800 |
| mac | 5000000 | r | prefix1 | 20 | truncated | 15.553 | 13.259 | 13.918 | 15.553 |
| mac | 5000000 | pa fal | multi | 20 | truncated | 27.771 | 20.761 | 27.118 | 27.771 |
| mac | 10000000 | zqzqzq | miss | 0 | complete | 17.216 | 0.010 | 0.048 | 17.216 |
| mac | 10000000 | nim-rue-zo-5000000 | exact | 1 | complete | 9.357 | 0.291 | 0.380 | 9.357 |
| mac | 10000000 | 5000000 | rare | 1 | complete | 0.030 | 0.014 | 0.030 | 0.073 |
| mac | 10000000 | nim | mid | 20 | truncated | 57.137 | 12.014 | 12.839 | 57.137 |
| mac | 10000000 | gor | broad | 20 | truncated | 22.853 | 11.999 | 12.422 | 22.853 |
| mac | 10000000 | g | prefix1 | 20 | truncated | 15.645 | 11.877 | 12.252 | 15.645 |
| mac | 10000000 | nim rue | multi | 20 | truncated | 184.810 | 20.383 | 25.523 | 184.810 |
| ufo | 100000 | zqzqzq | miss | 0 | complete | 0.127 | 0.010 | 0.014 | 0.127 |
| ufo | 100000 | ser-rue-rue-0050000 | exact | 1 | complete | 0.218 | 0.173 | 0.183 | 0.218 |
| ufo | 100000 | 0050000 | rare | 1 | complete | 0.015 | 0.014 | 0.015 | 0.015 |
| ufo | 100000 | tan | mid | 20 | truncated | 8.254 | 7.729 | 8.022 | 8.254 |
| ufo | 100000 | qin | broad | 20 | truncated | 7.909 | 7.762 | 8.219 | 8.909 |
| ufo | 100000 | q | prefix1 | 20 | truncated | 7.691 | 7.653 | 7.723 | 7.729 |
| ufo | 100000 | ser rue | multi | 20 | complete | 30.105 | 30.202 | 30.669 | 30.876 |
| ufo | 1000000 | zqzqzq | miss | 0 | complete | 0.136 | 0.010 | 0.016 | 0.136 |
| ufo | 1000000 | dex-fal-bro-0500000 | exact | 1 | complete | 0.313 | 0.254 | 0.258 | 0.313 |
| ufo | 1000000 | 0500000 | rare | 1 | complete | 0.016 | 0.014 | 0.015 | 0.016 |
| ufo | 1000000 | hen | mid | 20 | truncated | 11.102 | 10.679 | 10.888 | 11.102 |
| ufo | 1000000 | qin | broad | 20 | truncated | 10.784 | 10.507 | 10.616 | 10.784 |
| ufo | 1000000 | q | prefix1 | 20 | truncated | 10.370 | 10.482 | 10.594 | 10.632 |
| ufo | 1000000 | dex fal | multi | 20 | truncated | 17.041 | 16.717 | 17.009 | 17.041 |
| ufo | 5000000 | zqzqzq | miss | 0 | complete | 0.130 | 0.012 | 0.017 | 0.130 |
| ufo | 5000000 | pa-fal-vil-2500000 | exact | 1 | complete | 0.319 | 0.258 | 0.273 | 0.319 |
| ufo | 5000000 | 2500000 | rare | 1 | complete | 0.017 | 0.015 | 0.016 | 0.017 |
| ufo | 5000000 | ser | mid | 20 | truncated | 11.404 | 10.900 | 11.104 | 11.404 |
| ufo | 5000000 | rue | broad | 20 | truncated | 11.004 | 10.832 | 11.004 | 11.004 |
| ufo | 5000000 | r | prefix1 | 20 | truncated | 10.815 | 10.686 | 10.875 | 10.898 |
| ufo | 5000000 | pa fal | multi | 20 | truncated | 17.542 | 17.450 | 17.699 | 17.888 |
| ufo | 10000000 | zqzqzq | miss | 0 | complete | 0.138 | 0.011 | 0.017 | 0.138 |
| ufo | 10000000 | nim-rue-zo-5000000 | exact | 1 | complete | 0.351 | 0.256 | 0.270 | 0.351 |
| ufo | 10000000 | 5000000 | rare | 1 | complete | 0.016 | 0.015 | 0.015 | 0.016 |
| ufo | 10000000 | nim | mid | 20 | truncated | 12.381 | 11.821 | 12.003 | 12.381 |
| ufo | 10000000 | gor | broad | 20 | truncated | 12.246 | 11.850 | 12.036 | 12.246 |
| ufo | 10000000 | g | prefix1 | 20 | truncated | 11.810 | 11.793 | 11.904 | 12.584 |
| ufo | 10000000 | nim rue | multi | 20 | truncated | 17.851 | 17.794 | 17.912 | 18.156 |
| rog16-windows | 100000 | zqzqzq | miss | 0 | complete | 0.228 | 0.027 | 0.062 | 0.228 |
| rog16-windows | 100000 | ser-rue-rue-0050000 | exact | 1 | complete | 0.538 | 0.502 | 0.698 | 0.714 |
| rog16-windows | 100000 | 0050000 | rare | 1 | complete | 0.069 | 0.036 | 0.044 | 0.069 |
| rog16-windows | 100000 | tan | mid | 20 | truncated | 26.140 | 26.773 | 30.189 | 32.496 |
| rog16-windows | 100000 | qin | broad | 20 | truncated | 26.907 | 27.406 | 30.204 | 30.210 |
| rog16-windows | 100000 | q | prefix1 | 20 | truncated | 29.468 | 24.893 | 29.247 | 29.468 |
| rog16-windows | 100000 | ser rue | multi | 20 | complete | 114.906 | 111.465 | 123.358 | 123.528 |
| rog16-windows | 1000000 | zqzqzq | miss | 0 | complete | 0.304 | 0.041 | 0.068 | 0.304 |
| rog16-windows | 1000000 | dex-fal-bro-0500000 | exact | 1 | complete | 1.379 | 0.508 | 0.892 | 1.379 |
| rog16-windows | 1000000 | 0500000 | rare | 1 | complete | 0.041 | 0.036 | 0.052 | 0.061 |
| rog16-windows | 1000000 | hen | mid | 20 | truncated | 34.949 | 33.408 | 42.049 | 42.710 |
| rog16-windows | 1000000 | qin | broad | 20 | truncated | 37.714 | 30.060 | 37.714 | 38.773 |
| rog16-windows | 1000000 | q | prefix1 | 20 | truncated | 27.420 | 29.923 | 35.211 | 36.726 |
| rog16-windows | 1000000 | dex fal | multi | 20 | truncated | 47.254 | 54.986 | 66.269 | 66.951 |
| rog16-windows | 5000000 | zqzqzq | miss | 0 | complete | 0.260 | 0.024 | 0.034 | 0.260 |
| rog16-windows | 5000000 | pa-fal-vil-2500000 | exact | 1 | complete | 3.992 | 0.452 | 0.735 | 3.992 |
| rog16-windows | 5000000 | 2500000 | rare | 1 | complete | 0.039 | 0.033 | 0.039 | 0.039 |
| rog16-windows | 5000000 | ser | mid | 20 | truncated | 52.453 | 23.316 | 24.194 | 52.453 |
| rog16-windows | 5000000 | rue | broad | 20 | truncated | 66.568 | 26.144 | 40.860 | 66.568 |
| rog16-windows | 5000000 | r | prefix1 | 20 | truncated | 61.609 | 23.656 | 39.495 | 61.609 |
| rog16-windows | 5000000 | pa fal | multi | 20 | truncated | 108.844 | 41.679 | 69.080 | 108.844 |
| rog16-windows | 10000000 | zqzqzq | miss | 0 | complete | 0.319 | 0.038 | 0.056 | 0.319 |
| rog16-windows | 10000000 | nim-rue-zo-5000000 | exact | 1 | complete | 2.848 | 0.493 | 1.154 | 2.848 |
| rog16-windows | 10000000 | 5000000 | rare | 1 | complete | 0.041 | 0.034 | 0.050 | 0.122 |
| rog16-windows | 10000000 | nim | mid | 20 | truncated | 94.779 | 24.802 | 35.290 | 94.779 |
| rog16-windows | 10000000 | gor | broad | 20 | truncated | 70.519 | 24.004 | 32.173 | 70.519 |
| rog16-windows | 10000000 | g | prefix1 | 20 | truncated | 25.579 | 25.846 | 29.249 | 29.793 |
| rog16-windows | 10000000 | nim rue | multi | 20 | truncated | 87.641 | 42.443 | 49.515 | 87.641 |

## Environment

- **mac**: host=MacBook Pro (Apple M4 Pro, 14 cores, 48 GiB); os=macOS 27.2.1 (Darwin 27.2.0); filesystem=APFS internal volume (/Users/hk/tmp, for the final 1M-10M runs and the 100k rerun); the earlier external-volume attempt was discarded; rustc=1.100.0 (0ef1bc386 2026-11-09); build=cargo build --release -p kuntu-bench (scratch copy of fb5d007); fixture_location=/Users/hk/tmp/ku2-fb5d007-mac/fixtures (temp, deleted per scale)
- **ufo**: host=ufo (Intel i7-13700K, 24 threads, 62 GiB); os=Ubuntu 24.04.5, Linux 7.0.0-43-generic; filesystem=ext4 on /dev/nvme1n1p2 (104 GiB free at start); rustc=1.100.0 (0ef1bc386 2026-11-09); build=cargo-slot cargo build --release -p kuntu-bench in clean temp ~/kuntu-ku2-fb5d007; fixture_location=/home/hk/kuntu-ku2-fb5d007/fixtures
- **rog16-windows**: host=rog16-windows (Intel i7-11800H per WMI, 16 logical processors, 23.7 GiB RAM); os=Windows 11 Pro; filesystem=NTFS on C: (380 GB free at start); rustc=1.99.0 (b940084d7 2026-09-28); build=cargo build --release -p kuntu-bench in clean temp C:\Users\shenh\kuntu-ku2-fb5d007; fixture_location=C:\Users\shenh\kfsb-ku2-fb5d007 (temp, deleted per scale; live ~/.kuntu not present and not touched)

## Not measured / caveats

- WAL peak size (the bench does not sample the WAL)
- OS page cache not dropped between runs (cold = run 1, not disk-cold)
- rog16-windows peak RSS: the wrapper reports null (Start-Process -Wait does not expose the peak), so Windows memory is not measured
- rog16-windows 5M rerun build took 2250 s versus 474 s in the invalid run; the cause of the slower build is not analysed
- rog16-windows 5M run 1 was invalid (0 hits on every query, 156040-byte DB, reported ok). It is kept as raw/rog16-windows-5000000.run1-invalid-0hits.json and excluded. The cause is not confirmed: it ran while an orphaned 10M bench and cleanup were touching the same parent folder. The rog16 5M result in this report is a clean rerun into a fresh folder (3.29 GB DB, real hits).
- Mac runs at 1M+ were moved to the internal disk after an aborted run on the external Portable2TB volume; the 100k external run was replaced
- Non-ok outcomes across all timed runs: 0. Unstable hit counts: none.
