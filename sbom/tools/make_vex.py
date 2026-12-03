"""Writes a CycloneDX 1.6 VEX for Better Bing Wallpaper v1.1.0, linked to the SBOM by BOM-Link.
Usage: python make_vex.py <sbom.cdx.json> <osv.json> <out.vex.cdx.json>
The analysis text below was written by hand after reading each advisory and the code that uses the crate.
"""
import json, sys, uuid, datetime
sbom_path, osv_path, out_path = sys.argv[1:4]
sbom = json.load(open(sbom_path, encoding="utf-8"))
osv = json.load(open(osv_path, encoding="utf-8"))
serial = sbom["serialNumber"].removeprefix("urn:uuid:")
app = sbom["metadata"]["component"]
def bom_link(ref):
    return f"urn:cdx:{serial}/{sbom['version']}#{ref}"
now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")
rustsec = {"name": "RustSec", "url": "https://rustsec.org/"}

analysis = {
    "RUSTSEC-2026-0253": dict(
        cwes=[416, 415],
        rating={"severity": "unknown", "method": "other",
                "justification": "No CVSS score. RustSec classifies it as informational: unsound (memory-safety bug reachable from safe code under specific conditions)."},
        recommendation="No action needed for v1.1.0. Pick up lru 0.18.2 or later when iced / cryoglyph move to it; lru 0.16.4 is pinned by cryoglyph 0.1.0 through iced_wgpu 0.14.",
        state="not_affected", justification="protected_by_compiler", status="unaffected",
        detail=("Affected crate: lru 0.16.4 (fixed in 0.18.2), used only by cryoglyph 0.1.0, the text renderer of iced_wgpu 0.14 "
                "(the GPU renderer; the default renderer is tiny-skia). The bug needs all of: (1) a key type whose Drop panics, "
                "(2) an unwinding panic, (3) the panic caught with catch_unwind so the cache is used again. None can happen here: "
                "(a) the release build sets panic = \"abort\" in Cargo.toml, so any panic ends the process and nothing can touch the cache afterwards; "
                "catch_unwind cannot catch anything under abort. "
                "(b) cryoglyph's only LruCache is LruCache<cosmic_text::CacheKey, GlyphDetails>; CacheKey derives Copy, and Rust does not allow Drop on Copy types, so the key drop cannot panic. "
                "Either (a) or (b) alone rules out the trigger. Supporting point: (c) cryoglyph does not call LruCache::pop() (the function named in the advisory); it calls get, get_or_insert, peek_lru and pop_lru on a cache created with unbounded_with_hasher. "
                "pop_lru in lru 0.16.4 unlinks the node (remove_last calls detach) before the key is returned, so the key drop happens after the list is consistent. "
                "Checked against the crate sources in the cargo registry for the locked versions.")),
    "RUSTSEC-2026-0192": dict(
        cwes=[],
        rating={"severity": "info", "method": "other",
                "justification": "Maintenance notice (RustSec informational: unmaintained). No vulnerability is reported."},
        recommendation="No fix is available or needed for a specific flaw. Replace when iced / cosmic-text move to a maintained font parser (the advisory suggests skrifa); not something this app can change on its own.",
        state="in_triage", justification=None, status="unknown",
        detail=("Not a vulnerability: the author declared ttf-parser 0.25.1 unmaintained. It is linked through fontdb 0.23 <- cosmic-text 0.15 <- iced 0.14 "
                "and parses the fonts in the Windows system font folders (cosmic-text calls fontdb load_system_fonts); the app loads no fonts from the network or from user files. "
                "Abusing a future parser bug would need a malicious font installed in the system font folder, which already requires write access to the machine. "
                "Left in_triage as an open maintenance item rather than marked not_affected, because no VEX justification honestly applies to an unmaintained notice.")),
}

vulns = []
for vid, adv in osv["advisories"].items():
    a = analysis[vid]  # KeyError if OSV reports something not assessed by hand
    crates = ", ".join(r.removeprefix("pkg:cargo/") for r in osv["hits"][vid])
    v = {
        "bom-ref": vid,
        "id": vid,
        "source": {**rustsec, "url": f"https://rustsec.org/advisories/{vid}.html"},
        "references": [{"id": x, "source": {"name": "OSV", "url": f"https://osv.dev/vulnerability/{x}"}} for x in [vid] + (adv.get("aliases") or [])],
        "ratings": [{"source": rustsec, **a["rating"]}],
        "description": f"{adv.get('summary')} (crate: {crates})",
        "recommendation": a["recommendation"],
        "advisories": [{"url": r["url"]} for r in adv.get("references", [])],
        "published": adv.get("published"),
        "updated": adv.get("modified"),
        "analysis": {"state": a["state"], "detail": a["detail"], "firstIssued": now, "lastUpdated": now},
        "affects": [{"ref": bom_link(app["bom-ref"]), "versions": [{"version": app["version"], "status": a["status"]}]}],
        "properties": [{"name": "affected-component", "value": bom_link(r)} for r in osv["hits"][vid]],
    }
    if a["cwes"]:
        v["cwes"] = a["cwes"]
    if a["justification"]:
        v["analysis"]["justification"] = a["justification"]
    vulns.append({k: val for k, val in v.items() if val is not None})

vex = {
    "bomFormat": "CycloneDX",
    "specVersion": "1.6",
    "serialNumber": f"urn:uuid:{uuid.uuid4()}",
    "version": 1,
    "metadata": {
        "timestamp": now,
        "tools": {"components": [{"type": "application", "name": "make_vex.py",
                                  "description": "OSV.dev querybatch over every crates.io component in the SBOM, assessed by hand."}]},
        "component": {"type": "application", "bom-ref": app["bom-ref"], "name": app["name"], "version": app["version"], "purl": app["purl"]},
        "properties": [
            {"name": "sbom", "value": f"{sbom['serialNumber']} (better-bing-wallpaper-1.1.0.cdx.json)"},
            {"name": "scan:source", "value": f"OSV.dev API (crates.io ecosystem: RustSec and GitHub advisories), queried {now[:10]}"},
            {"name": "scan:coverage", "value": f"{osv['queried']} crates.io components, linked and compile-time-only, all queried; {len(vulns)} advisories found; every one is assessed here."},
            {"name": "scan:not-covered", "value": "Rust std 1.100.1 and the MinGW-w64 / libgcc runtime were not queried (OSV has no ecosystem for them). Yanked crates were not checked (cargo-audit not installed)."},
        ],
    },
    "vulnerabilities": vulns,
}
json.dump(vex, open(out_path, "w", encoding="utf-8", newline="\n"), indent=2, ensure_ascii=False)
for v in vulns:
    print(v["id"], v["analysis"]["state"], v["analysis"].get("justification"), v["affects"][0]["ref"])
