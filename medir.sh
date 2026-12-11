X=$(find /e/Claude/talho/target/release -name 'medir*.exe' | head -1); P=/e/e_ComfyUI/ireabaokan/projetos
for f in "$P/os-que-brincam-depois/magnolia.stl" "$P/o-calor-da-rua/maria+navalha.stl" "$P/o-calor-da-rua/zé_pelintra.stl" "$P/o-calor-da-rua/exu-mirim/mirim.3mf"; do echo "=== $f"; "$X" "$(cygpath -w "$f")" "$@" 2>&1 | grep -v "  detalhe"; done
