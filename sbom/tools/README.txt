How the SBOM and VEX for v1.1.0 were made (run from the repo root, offline except step 3):

1. cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-gnu --locked --offline > meta.json
2. cargo tree -e normal,no-proc-macro --target x86_64-pc-windows-gnu --prefix none --locked --offline -f "{p}"  -> tree_linked.txt (unique lines, " (*)" removed)
   cargo tree -e normal,build        --target x86_64-pc-windows-gnu --prefix none --locked --offline -f "{p}"  -> tree_all.txt   (same, " (proc-macro)" removed)
   python -I make_sbom.py meta.json Cargo.lock tree_linked.txt tree_all.txt sbom/better-bing-wallpaper-<ver>.cdx.json
3. python -I osv_query.py sbom/better-bing-wallpaper-<ver>.cdx.json osv.json     (queries api.osv.dev)
4. Assess every advisory by hand, edit the `analysis` table in make_vex.py, then
   python -I make_vex.py sbom/...cdx.json osv.json sbom/...vex.cdx.json
5. python -I check.py sbom/...cdx.json sbom/...vex.cdx.json    (structural checks, not full schema validation)

For a new release, update the hard-coded version, exe SHA-256, size, commit and toolchain versions in make_sbom.py.
The SBOM serial is derived from the version and commit; if the content changes for the same release, raise "version".
