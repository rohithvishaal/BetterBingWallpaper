"""Query OSV.dev for every crates.io component in the SBOM; save full advisories."""
import json, sys, urllib.request
sbom_path, out_path = sys.argv[1:3]
b = json.load(open(sbom_path, encoding="utf-8"))
comps = [c for c in b["components"] if c.get("purl", "").startswith("pkg:cargo/")]
def post(url, body):
    req = urllib.request.Request(url, data=json.dumps(body).encode(), headers={"Content-Type": "application/json", "User-Agent": "sbom-vex-script"})
    return json.load(urllib.request.urlopen(req, timeout=60))
queries = [{"package": {"ecosystem": "crates.io", "name": c["name"]}, "version": c["version"]} for c in comps]
res = post("https://api.osv.dev/v1/querybatch", {"queries": queries})["results"]
hits = {}
for c, r in zip(comps, res):
    assert "next_page_token" not in r, c["name"]
    for v in r.get("vulns", []):
        hits.setdefault(v["id"], []).append(c["bom-ref"])
full = {}
for vid in hits:
    req = urllib.request.Request(f"https://api.osv.dev/v1/vulns/{vid}", headers={"User-Agent": "sbom-vex-script"})
    full[vid] = json.load(urllib.request.urlopen(req, timeout=60))
json.dump({"queried": len(comps), "hits": hits, "advisories": full}, open(out_path, "w", encoding="utf-8"), indent=1)
print("queried", len(comps), "advisories", len(hits))
for vid, refs in hits.items():
    a = full[vid]
    print(vid, refs, "|", a.get("summary"), "| aliases", a.get("aliases"), "| informational:", (a.get("database_specific") or {}).get("informational"))
