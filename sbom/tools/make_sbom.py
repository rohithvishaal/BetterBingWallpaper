"""Builds a CycloneDX 1.6 SBOM for the Better Bing Wallpaper v1.1.0 Windows exe.

Inputs: cargo metadata (filtered to x86_64-pc-windows-gnu), Cargo.lock (checksums).
Scope: crates linked into the exe are "required"; crates that only run at compile time
(build scripts, proc-macros and their dependencies) are "excluded", with a property saying so.
Usage: python make_sbom.py <meta.json> <Cargo.lock> <tree_linked.txt> <tree_all.txt> <out.json>
"""
import json, sys, tomllib, uuid, datetime

meta_path, lock_path, tree_linked_path, tree_all_path, out_path = sys.argv[1:6]
meta = json.load(open(meta_path, encoding="utf-8"))
lock = tomllib.load(open(lock_path, "rb"))
checksums = {(p["name"], p["version"]): p.get("checksum") for p in lock["package"]}

pkgs = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
root = meta["resolve"]["root"]

def deps_of(node_id, kinds):
    out = []
    for d in nodes[node_id]["deps"]:
        if any(k["kind"] in kinds for k in d["dep_kinds"]):
            out.append(d["pkg"])
    return out

# Sets come from `cargo tree` (resolver-2 features, Windows target), not from the
# feature-unified metadata graph, which over-counts.
#   tree_linked.txt: -e normal,no-proc-macro  -> code linked into the exe
#   tree_all.txt:    -e normal,build          -> everything compiled to build it
def read_tree(path):
    out = set()
    for line in open(path, encoding="utf-8-sig"):
        line = line.strip()
        if not line:
            continue
        name, ver = line.split()[:2]
        out.add((name, ver.lstrip("v")))
    return out
tree_linked = read_tree(tree_linked_path)
tree_all = read_tree(tree_all_path)
by_nv = {(p["name"], p["version"]): pid for pid, p in pkgs.items()}
missing = (tree_all - set(by_nv))
assert not missing, missing
root_nv = (pkgs[root]["name"], pkgs[root]["version"])
runtime = {by_nv[nv] for nv in tree_linked if nv != root_nv}
build_only = {by_nv[nv] for nv in tree_all if nv != root_nv} - runtime
def is_proc_macro(pid):
    return any("proc-macro" in t["kind"] for t in pkgs[pid]["targets"])

def ref(pid):
    p = pkgs[pid]
    return f"pkg:cargo/{p['name']}@{p['version']}"

def author(a):
    # Cargo author strings look like "Name <email>"; CycloneDX has separate fields.
    if a.endswith(">") and " <" in a:
        name, email = a[:-1].rsplit(" <", 1)
        return {"name": name.strip(), "email": email.strip()}
    return {"name": a}

def component(pid, scope):
    p = pkgs[pid]
    c = {
        "type": "library",
        "bom-ref": ref(pid),
        "name": p["name"],
        "version": p["version"],
        "scope": scope,
        "purl": ref(pid),
    }
    if p.get("description"):
        c["description"] = " ".join(p["description"].split())
    if p.get("license"):
        # Old crates use "A/B", which is not SPDX; it means "A OR B".
        c["licenses"] = [{"expression": " OR ".join(x.strip() for x in p["license"].split("/"))}]
    elif p.get("license_file"):
        c["licenses"] = [{"license": {"name": "See license file in crate: " + p["license_file"]}}]
    cs = checksums.get((p["name"], p["version"]))
    if cs:
        c["hashes"] = [{"alg": "SHA-256", "content": cs}]
    refs = []
    if p.get("repository"):
        refs.append({"type": "vcs", "url": p["repository"]})
    if p.get("homepage"):
        refs.append({"type": "website", "url": p["homepage"]})
    refs.append({"type": "distribution", "url": f"https://crates.io/crates/{p['name']}/{p['version']}"})
    c["externalReferences"] = refs
    if p.get("authors"):
        c["authors"] = [author(a) for a in p["authors"]]
    if scope == "excluded":
        kind = "proc-macro" if is_proc_macro(pid) else "build script or proc-macro support library"
        c["properties"] = [{"name": "compile-time-only", "value": kind},
                           {"name": "note", "value": "Runs only at compile time (build script, proc-macro, or a dependency of one); not linked into the exe."}]
    return c

app_ref = "pkg:github/rohithvishaal/BetterBingWallpaper@v1.1.0"
toolchain = [
    {
        "type": "library", "bom-ref": "rust-std@1.100.1", "group": "rust-lang", "name": "std",
        "version": "1.100.1", "scope": "required",
        "description": "Rust standard library (core, alloc, std), statically linked. Toolchain stable-x86_64-pc-windows-gnu, rustc 1.100.1 (20ddd0171 2026-11-25).",
        "licenses": [{"expression": "MIT OR Apache-2.0"}],
        "cpe": "cpe:2.3:a:rust-lang:rust:1.100.1:*:*:*:*:*:*:*",
        "externalReferences": [{"type": "vcs", "url": "https://github.com/rust-lang/rust"}],
    },
    {
        "type": "library", "bom-ref": "mingw-w64-runtime@gcc-16.2.0", "group": "mingw-w64", "name": "mingw-w64 CRT startup and libgcc runtime",
        "version": "gcc 16.2.0 (MinGW-W64 x86_64-ucrt-posix-seh, WinLibs r3)", "scope": "required",
        "description": "C runtime startup code and GCC support library (unwinder) statically linked by the GNU toolchain. The exe imports only Windows system DLLs (including the Universal CRT api-ms-win-crt-*).",
        "licenses": [{"expression": "ZPL-2.1 AND GPL-3.0-or-later WITH GCC-exception-3.1"}],
        "externalReferences": [{"type": "website", "url": "https://winlibs.com/"}, {"type": "vcs", "url": "https://github.com/mingw-w64/mingw-w64"}],
    },
]

components = [component(pid, "required") for pid in sorted(runtime, key=lambda i: (pkgs[i]["name"], pkgs[i]["version"]))]
components += [component(pid, "excluded") for pid in sorted(build_only, key=lambda i: (pkgs[i]["name"], pkgs[i]["version"]))]
components += toolchain

included = runtime | build_only
dependencies = []
rootdeps = [ref(d) for d in deps_of(root, {None, "build"}) if d in included] + ["rust-std@1.100.1", "mingw-w64-runtime@gcc-16.2.0"]
dependencies.append({"ref": app_ref, "dependsOn": sorted(set(rootdeps))})
for t in toolchain:
    dependencies.append({"ref": t["bom-ref"], "dependsOn": []})
for pid in sorted(included, key=ref):
    ds = sorted({ref(d) for d in deps_of(pid, {None, "build"}) if d in included})
    dependencies.append({"ref": ref(pid), "dependsOn": ds})

root_pkg = pkgs[root]
bom = {
    "bomFormat": "CycloneDX",
    "specVersion": "1.6",
    # Deterministic, so the VEX BOM-Links keep working if this is rerun.
    "serialNumber": f"urn:uuid:{uuid.uuid5(uuid.NAMESPACE_URL, app_ref + '#6016460')}",
    "version": 1,
    "metadata": {
        "timestamp": datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z"),
        "lifecycles": [{"phase": "build"}],
        "tools": {"components": [
            {"type": "application", "name": "cargo metadata", "version": "1.100.1"},
            {"type": "application", "name": "make_sbom.py", "description": "Converts cargo metadata and Cargo.lock to CycloneDX; compile-time-only crates are marked scope=excluded."},
        ]},
        "component": {
            "type": "application",
            "bom-ref": app_ref,
            "name": "better-bing-wallpaper",
            "version": root_pkg["version"],
            "description": " ".join((root_pkg.get("description") or "").split()),
            "purl": app_ref,
            "hashes": [{"alg": "SHA-256", "content": "7a69f0f1f8acb52d98041d5edaa23d8d131d8bbb372a219433b669aa589b5831"}],
            "externalReferences": [
                {"type": "vcs", "url": "https://github.com/rohithvishaal/BetterBingWallpaper"},
                {"type": "distribution", "url": "https://github.com/rohithvishaal/BetterBingWallpaper/releases/download/v1.1.0/better-bing-wallpaper.exe"},
            ],
            "properties": [
                {"name": "build:commit", "value": "6016460"},
                {"name": "build:target", "value": "x86_64-pc-windows-gnu"},
                {"name": "build:profile", "value": "release (opt-level 3, lto, codegen-units 1, panic abort, strip)"},
                {"name": "build:artifact", "value": "better-bing-wallpaper.exe (10770944 bytes)"},
                {"name": "license", "value": "No license is declared: Cargo.toml has no license field and the repository has no LICENSE file."},
            ],
        },
    },
    "components": components,
    "dependencies": dependencies,
}
json.dump(bom, open(out_path, "w", encoding="utf-8", newline="\n"), indent=2, ensure_ascii=False)
print(f"runtime crates: {len(runtime)}  build-only crates: {len(build_only)}  toolchain: {len(toolchain)}  total components: {len(components)}")
no_lic = [c["name"] for c in components if "licenses" not in c]
print("components without license info:", no_lic or "none")
print("components without checksum:", [c["name"] for c in components if "hashes" not in c and c["bom-ref"].startswith("pkg:cargo")] or "none")
