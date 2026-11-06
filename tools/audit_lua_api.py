"""Сверка экспортов Lua оригинала с именами в реализации движка (не доказательство поведения)."""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parents[1]
original = root.parent / "retruxxextra" / "lib"
ours = "\n".join(p.read_text(encoding="utf-8") for p in (root / "src").rglob("*.rs"))
globals_ = {}
methods = {}
parents = {}
for path in sorted(original.rglob("*.cpp")):
    source = path.read_text(encoding="utf-8", errors="replace")
    for match in re.finditer(r'(\w+)::GetBaseClass\s*\([^)]*\)\s*\{\s*(?://[^\n]*\n\s*)*return\s+(?:RT_CLASS_LOCAL\((?:\w+::)*(\w+)\)|&(?:\w+::)*m_class(\w+)|nullptr)', source):
        parents[match[1]] = match[2] or match[3] or ""
    for match in re.finditer(r'registerGlobalFunction\s*\(\s*&?\w+\s*,\s*"([^"]+)"', source):
        globals_[match[1]] = path.relative_to(original).as_posix()
    for match in re.finditer(r'RT_CLASS_EXPORT\s*\(\s*(\w+)\s*,\s*(?:m3d::)?METHOD\s*,\s*(\w+)', source):
        methods[(match[1], match[2])] = path.relative_to(original).as_posix()

if "--write-manifest" in sys.argv:
    (root / "src/script/classes.tsv").write_bytes("".join(f"{c}\t{p}\n" for c, p in sorted(parents.items())).encode())
    lines = [f"GLOBAL\t{name}\t{path}\n" for name, path in sorted(globals_.items())]
    lines += [f"METHOD\t{cls}:{name}\t{path}\n" for (cls, name), path in sorted(methods.items())]
    (root / "src/script/exports.tsv").write_bytes("".join(lines).encode())

print(f"Глобальные функции: {len(globals_)}; экспорты методов классов: {len(methods)}")
for name, path in sorted(globals_.items()):
    if f'"{name}"' not in ours:
        print(f"GLOBAL {name} ({path})")
for (cls, name), path in sorted(methods.items()):
    if f'"{name}"' not in ours:
        print(f"METHOD {cls}:{name} ({path})")
