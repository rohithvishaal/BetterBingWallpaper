import json, sys, re
sb = json.load(open(sys.argv[1], encoding="utf-8")); vx = json.load(open(sys.argv[2], encoding="utf-8"))
errs = []
def need(c, m):
    if not c: errs.append(m)
for b in (sb, vx):
    need(b["bomFormat"] == "CycloneDX" and b["specVersion"] == "1.6", "header")
    need(re.fullmatch(r"urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", b["serialNumber"]), "serial")
    need(re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", b["metadata"]["timestamp"]), "timestamp")
ext_types = {"vcs", "website", "distribution", "issue-tracker", "documentation"}
refs = [c["bom-ref"] for c in sb["components"]] + [sb["metadata"]["component"]["bom-ref"]]
need(len(refs) == len(set(refs)), "duplicate bom-ref")
for p in sb["metadata"]["lifecycles"]: need(p["phase"] in {"design","pre-build","build","post-build","operations","discovery","decommission"}, "phase")
for c in sb["components"] + [sb["metadata"]["component"]]:
    n = c["name"]
    need(c["type"] in {"application", "library"}, f"type {n}")
    need(c.get("scope", "required") in {"required", "optional", "excluded"}, f"scope {n}")
    for h in c.get("hashes", []): need(h["alg"] == "SHA-256" and re.fullmatch(r"[0-9a-f]{64}", h["content"]), f"hash {n}")
    for e in c.get("externalReferences", []): need(e["type"] in ext_types and e["url"].startswith("https://"), f"extref {n} {e}")
    if "licenses" in c: need(len(c["licenses"]) == 1 and set(c["licenses"][0]) == {"expression"}, f"licenses {n}")
    if c.get("purl", "").startswith("pkg:cargo/"): need(c["purl"] == f"pkg:cargo/{n}@{c['version']}", f"purl {n}")
for d in sb["dependencies"]:
    need(d["ref"] in refs and all(x in refs for x in d["dependsOn"]), f"dep {d['ref']}")
need({d["ref"] for d in sb["dependencies"]} == set(refs), "every component has a dependency entry")
serial = sb["serialNumber"].removeprefix("urn:uuid:")
states = {"resolved","resolved_with_pedigree","exploitable","in_triage","false_positive","not_affected"}
justs = {"code_not_present","code_not_reachable","requires_configuration","requires_dependency","requires_environment","protected_by_compiler","protected_at_runtime","protected_at_perimeter","protected_by_mitigating_control"}
for v in vx["vulnerabilities"]:
    a = v["analysis"]
    need(a["state"] in states, "state"); need(a.get("justification", "code_not_present") in justs, "justification")
    need(a["state"] != "not_affected" or "justification" in a, "not_affected needs justification")
    for r in v["ratings"]: need(r["severity"] in {"critical","high","medium","low","info","none","unknown"} and r["method"] in {"CVSSv2","CVSSv3","CVSSv31","CVSSv4","OWASP","SSVC","other"}, "rating")
    for af in v["affects"] + [{"ref": p["value"]} for p in v["properties"]]:
        m = re.fullmatch(r"urn:cdx:([0-9a-f-]+)/(\d+)#(.+)", af["ref"])
        need(m and m[1] == serial and int(m[2]) == sb["version"] and m[3] in refs, f"bom-link {af['ref']}")
    for ver in v["affects"][0]["versions"]: need(ver["status"] in {"affected","unaffected","unknown"}, "status")
print("errors:", errs or "none")
print("components", len(sb["components"]), "deps", len(sb["dependencies"]), "vulns", len(vx["vulnerabilities"]))
