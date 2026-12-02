"""Consolidate KU-2 per-scale bench JSON files into one structured report.

Reads <raw_dir>/<machine>-<files>.json (written by scripts/ku2_run.py or ku2_run.ps1)
and writes <out_dir>/ku2-fb5d007-report.json plus <out_dir>/KU-2-fb5d007-summary.md.
Missing or skipped scales are recorded as such, never dropped.
"""
import json
import os
import sys
from datetime import datetime, timezone

RAW, OUT = sys.argv[1], sys.argv[2]
MACHINES = ["mac", "ufo", "rog16-windows"]
SCALES = [100000, 1000000, 5000000, 10000000]
ENV = json.load(open(os.path.join(RAW, "environment.json"), encoding="utf-8-sig"))


def cold_ms(records, query_id):
    for rec in records:
        if rec["query_id"] == query_id and rec["run"] == 1:
            return rec["query_total_ms"]
    return None


def outcome_counts(records, query_id):
    counts = {}
    for rec in records:
        if rec["query_id"] == query_id:
            counts[rec["outcome"]] = counts.get(rec["outcome"], 0) + 1
    return counts


rows, queries_flat = [], []
for machine in MACHINES:
    for files in SCALES:
        path = os.path.join(RAW, f"{machine}-{files}.json")
        if not os.path.exists(path):
            rows.append({"machine": machine, "files": files, "status": "missing"})
            continue
        rep = json.load(open(path, encoding="utf-8-sig"))
        if "summaries" not in rep:
            rows.append({"machine": machine, "files": files, "status": "skipped",
                         "preflight": rep.get("preflight")})
            continue
        proc = rep.get("process", {})
        queries = []
        for s in rep["summaries"]:
            q = {
                "query_id": s["query_id"],
                "query_class": s["query_class"],
                "query": s["query"],
                "timed_runs": s["query_total_ms"]["n"],
                "p50_ms": s["query_total_ms"]["p50_ms"],
                "p95_ms": s["query_total_ms"]["p95_ms"],
                "max_ms": s["query_total_ms"]["max_ms"],
                "mean_ms": s["query_total_ms"]["mean_ms"],
                "cold_run1_ms": cold_ms(rep["records"], s["query_id"]),
                "engine_p50_ms": s["engine_lookup_ms"]["p50_ms"],
                "returned_hits": s["returned_hits"],
                "candidate_count": s["candidate_count"],
                "coverage": s["coverage"],
                "hits_stable": s["hits_stable"],
                "outcomes": outcome_counts(rep["records"], s["query_id"]),
            }
            queries.append(q)
            queries_flat.append({"machine": machine, "files": files, **q})
        rows.append({
            "machine": machine,
            "files": files,
            "status": "ok",
            "commit": rep["commit"],
            "os": rep["os"],
            "build_profile": rep["build_profile"],
            "runs": rep["runs"],
            "warmups": rep["warmups"],
            "unique_names": rep["unique_names"],
            "build_ms": rep["build_ms"],
            "db_bytes": rep["db_bytes"],
            "peak_rss_bytes": proc.get("peak_rss_bytes"),
            "wall_s": proc.get("wall_s"),
            "preflight": proc.get("preflight"),
            "queries": queries,
        })

ok = [r for r in rows if r["status"] == "ok"]
failures = sum(1 for r in ok for q in r["queries"] for k in q["outcomes"] if k != "ok")
unstable = [f"{r['machine']}-{r['files']}:{q['query_id']}" for r in ok for q in r["queries"] if not q["hits_stable"]]
report = {
    "schema": "kuntu-ku2-report/1",
    "generated_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "commit": "fb5d0073586acd4e87d15f9a17c5ad852473da57",
    "bench": {"crate": "kuntu-bench (from lane/ku-bench 55ade5f, unchanged)", "schema": "kuntu-bench/1",
              "runs_per_query": 31, "warmups": 0, "names": "unique", "limit": 20, "seed": 1},
    "environment": ENV,
    "scales": rows,
    "totals": {"scales_ok": len(ok), "scales_total": len(rows), "timed_runs_total": sum(q["timed_runs"] for r in ok for q in r["queries"]),
               "non_ok_outcomes": failures, "unstable_hit_counts": unstable},
    "not_measured": ["WAL peak size (the bench does not sample the WAL)",
                     "OS page cache not dropped between runs (cold = run 1, not disk-cold)",
                     "rog16-windows peak RSS: the wrapper reports null (Start-Process -Wait does not expose the peak), so Windows memory is not measured",
                     "rog16-windows 5M rerun build took 2250 s versus 474 s in the invalid run; the cause of the slower build is not analysed",
                     "rog16-windows 5M run 1 was invalid (0 hits on every query, 156040-byte DB, reported ok). It is kept as raw/rog16-windows-5000000.run1-invalid-0hits.json and excluded. The cause is not confirmed: it ran while an orphaned 10M bench and cleanup were touching the same parent folder. The rog16 5M result in this report is a clean rerun into a fresh folder (3.29 GB DB, real hits).",
                     "Mac runs at 1M+ were moved to the internal disk after an aborted run on the external Portable2TB volume; the 100k external run was replaced"],
}
os.makedirs(OUT, exist_ok=True)
json.dump(report, open(os.path.join(OUT, "ku2-fb5d007-report.json"), "w"), indent=2)
open(os.path.join(OUT, "ku2-fb5d007-report.json"), "a").write("\n")

lines = ["# KU-2 benchmark, Kuntu main @ fb5d007", "",
         f"Generated {report['generated_utc']}. Bench: kuntu-bench (KU-1), release, 31 timed runs per query, unique names, no warm-up. p50/p95/max are over all 31 timed runs; cold = run 1.", "",
         "## Scales", "",
         "| machine | files | status | build_ms | db_MiB | peak_RSS_GiB | wall_s |", "|---|---|---|---|---|---|---|"]
for r in rows:
    if r["status"] != "ok":
        lines.append(f"| {r['machine']} | {r['files']} | {r['status']} | - | - | - | - |")
        continue
    lines.append(f"| {r['machine']} | {r['files']} | ok | {r['build_ms']:.0f} | {r['db_bytes']/2**20:.1f} | "
                 f"{(r['peak_rss_bytes'] or 0)/2**30:.2f} | {r['wall_s']} |")
lines += ["", "## Query latency (ms): p50 / p95 / max over 31 timed runs", "",
          "| machine | files | query | class | hits | coverage | cold_run1 | p50 | p95 | max |", "|---|---|---|---|---|---|---|---|---|---|"]
for q in queries_flat:
    lines.append(f"| {q['machine']} | {q['files']} | {q['query']} | {q['query_class']} | {q['returned_hits']} | {q['coverage']} | "
                 f"{q['cold_run1_ms']:.3f} | {q['p50_ms']:.3f} | {q['p95_ms']:.3f} | {q['max_ms']:.3f} |")
lines += ["", "## Environment", ""]
for m, e in ENV.items():
    lines.append(f"- **{m}**: " + "; ".join(f"{k}={v}" for k, v in e.items()))
lines += ["", "## Not measured / caveats", ""] + [f"- {x}" for x in report["not_measured"]]
lines += [f"- Non-ok outcomes across all timed runs: {failures}. Unstable hit counts: {unstable or 'none'}."]
open(os.path.join(OUT, "KU-2-fb5d007-summary.md"), "w").write("\n".join(lines) + "\n")
print(f"scales ok {len(ok)}/{len(rows)}; non-ok outcomes {failures}; unstable {unstable or 'none'}")
