"""Keeps the threads of a processed Firefox profile that did the work, and
removes where Firefox was, what CPU ran it, and Firefox's telemetry."""
import gzip, json, os, sys
source, out, firefox = sys.argv[1], sys.argv[2], sys.argv[3]
p = json.load(gzip.open(source))
def keep(t):
    if t.get("eTLD+1"):
        return t["name"] == "GeckoMain"
    return t.get("processType") == "default" and t["name"] in ("GeckoMain", "Renderer", "Compositor")
kept = [i for i, t in enumerate(p["threads"]) if keep(t)]
new = {old: i for i, old in enumerate(kept)}
p["threads"] = [p["threads"][i] for i in kept]
pids = {t["pid"] for t in p["threads"]}
p["counters"] = [dict(c, mainThreadIndex=new[c["mainThreadIndex"]])
                 for c in p.get("counters", []) if c.get("mainThreadIndex") in new]
if "profilerOverhead" in p:
    p["profilerOverhead"] = [dict(o, mainThreadIndex=new[o["mainThreadIndex"]])
                             for o in p["profilerOverhead"] if o.get("mainThreadIndex") in new]
p["meta"].pop("CPUName", None)
# Telemetry, which is of the computer.
for t in p["threads"]:
    markers = t["markers"]
    keep = [i for i, d in enumerate(markers["data"]) if not (d and "Metric" in str(d.get("type")))]
    for key, column in markers.items():
        if isinstance(column, list) and len(column) == markers["length"]:
            markers[key] = [column[i] for i in keep]
    markers["length"] = len(keep)
text = json.dumps(p, separators=(",", ":")).replace(firefox, "/opt/firefox")
assert firefox not in text and os.path.expanduser("~") not in text and "GenuineIntel" not in text
with gzip.open(out, "wt", compresslevel=9) as f:
    f.write(text)
print([(t["name"], t.get("processName")) for t in p["threads"]], len(p["counters"]))
