"""Compare two note lists (JSON lists of {start,end,pitch}) with onset matching.
Usage: python -I tools/compare_notes.py reference.json estimate.json [tolerance_s]"""
import json, sys
ref = json.load(open(sys.argv[1])); est = json.load(open(sys.argv[2]))
tol = float(sys.argv[3]) if len(sys.argv) > 3 else 0.05
used = set(); tp = 0; dstart = []
for r in ref:
    best = None
    for j, e in enumerate(est):
        if j in used or e["pitch"] != r["pitch"]: continue
        d = abs(e["start"] - r["start"])
        if d <= tol and (best is None or d < best[0]): best = (d, j)
    if best: used.add(best[1]); tp += 1; dstart.append(best[0])
p = tp / max(len(est), 1); r_ = tp / max(len(ref), 1)
f = 2 * p * r_ / max(p + r_, 1e-9)
print(f"ref={len(ref)} est={len(est)} matched={tp} precision={p:.3f} recall={r_:.3f} F1={f:.3f} mean|dt|={sum(dstart)/max(len(dstart),1)*1000:.1f}ms")
