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
properties = {}
factories = {}
manual = {}
for path in sorted(original.rglob("*.cpp")):
    source = path.read_text(encoding="utf-8", errors="replace")
    for m in re.finditer(r'(\w+)::CreateObject\s*\(\s*\)\s*\{', source):
        end, depth = m.end(), 1
        while depth and end < len(source):
            depth += (source[end] == "{") - (source[end] == "}")
            end += 1
        body = source[m.end():end-1]
        factories[m[1]] = "new" if re.search(r'\bnew\s+', body) else "null" if "nullptr" in body else "other"
    constants = dict(re.findall(r'\b(STR_\w+)\s*=\s*"([^"]+)"', source))
    for m in re.finditer(r'm_propertiesMap\[("[^"]+"|STR_\w+)\]\s*=\s*(\d+)\s*;', source):
        functions = list(re.finditer(r'\b(\w+)::\w+\s*\(', source[:m.start()]))
        if not functions: continue
        name = m[1][1:-1] if m[1].startswith('"') else constants.get(m[1])
        if name: properties[(functions[-1][1], int(m[2]))] = name
    for match in re.finditer(r'(\w+)::GetBaseClass\s*\([^)]*\)\s*\{\s*(?://[^\n]*\n\s*)*return\s+(?:RT_CLASS_LOCAL\((?:\w+::)*(\w+)\)|&(?:\w+::)*m_class(\w+)|nullptr)', source):
        parents[match[1]] = match[2] or match[3] or ""
    for match in re.finditer(r'registerGlobalFunction\s*\(\s*&?\w+\s*,\s*"([^"]+)"', source):
        globals_[match[1]] = path.relative_to(original).as_posix()
    for match in re.finditer(r'lua_register\s*\(\s*L\s*,\s*"([^"]+)"', source):
        globals_[match[1]] = path.relative_to(original).as_posix()
    for file, cls in [("luavector.cpp", "CVector"), ("luaquaternion.cpp", "Quaternion"), ("luaaiparam.cpp", "AIParam")]:
        if path.name == file:
            for match in re.finditer(r'!strcmp\(\w+,\s*"([^"]+)"\)', source):
                manual[(cls, match[1])] = path.relative_to(original).as_posix()
    for match in re.finditer(r'RT_CLASS_EXPORT\s*\(\s*(\w+)\s*,\s*(?:m3d::)?METHOD\s*,\s*(\w+)', source):
        methods[(match[1], match[2])] = path.relative_to(original).as_posix()

if "--write-manifest" in sys.argv:
    (root / "src/script/classes.tsv").write_bytes("".join(f"{c}\t{p}\n" for c, p in sorted(parents.items())).encode())
    (root / "src/script/properties.tsv").write_bytes("".join(f"{c}\t{i}\t{n}\n" for (c, i), n in sorted(properties.items())).encode())
    (root / "src/script/factories.tsv").write_bytes("".join(f"{c}\t{factories.get(c, 'none')}\n" for c in sorted(parents)).encode())
    (root / "src/script/value_api.tsv").write_bytes("".join(f"VALUE\t{c}:{n}\t{p}\n" for (c, n), p in sorted(manual.items())).encode())
    lines = [f"GLOBAL\t{name}\t{path}\n" for name, path in sorted(globals_.items())]
    lines += [f"METHOD\t{cls}:{name}\t{path}\n" for (cls, name), path in sorted(methods.items())]
    (root / "src/script/exports.tsv").write_bytes("".join(lines).encode())

print(f"Глобальные функции: {len(globals_)}; экспорты методов классов: {len(methods)}")
for name, path in sorted(globals_.items()):
    if f'"{name}"' not in ours and name != "tostring":
        print(f"GLOBAL {name} ({path})")
for (cls, name), path in sorted(methods.items()):
    if f'"{name}"' not in ours:
        print(f"METHOD {cls}:{name} ({path})")
