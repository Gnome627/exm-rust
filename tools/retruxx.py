"""Выборка из клона retruxxextra без лишнего — чтобы не читать файлы оригинала кусками с запасом.

python engine/tools/retruxx.py fn <Класс::Метод|Метод> [--file часть_пути]  — тело функции целиком
python engine/tools/retruxx.py where <имя> [--max N]                       — строки с именем

Клон (только для чтения, туда ничего не коммитить) — `retruxxextra/` в корне игры; иначе --root <папка клона>
или переменная RETRUXX.
"""
import re
import sys
from pathlib import Path

import os

ROOT = None


def files(part=None):
    for p in ROOT.rglob("*"):
        if p.suffix in (".cpp", ".h", ".inl") and (not part or part in str(p)):
            yield p


def body(lines, start):
    depth, seen = 0, False
    for i in range(start, len(lines)):
        s = re.sub(r'"(\\.|[^"\\])*"|//.*', "", lines[i])
        depth += s.count("{") - s.count("}")
        seen = seen or "{" in s
        if seen and depth <= 0:
            return i
        if not seen and s.rstrip().endswith(";"):
            return None
    return None


def cmd_fn(name, part):
    short = name.split("::")[-1]
    pat = re.compile(r"(^|[\s:*&])" + re.escape(name) + r"\s*\(")
    found = 0
    for p in files(part):
        lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
        for i, line in enumerate(lines):
            if not pat.search(line) or line.strip().startswith(("//", "return", "if", "else")):
                continue
            if "::" not in name and short + "(" in line and re.search(r"[.>]\s*" + re.escape(short), line):
                continue
            end = body(lines, i)
            if end is None or end - i < 1:
                continue
            print(f"== {p.relative_to(ROOT)}:{i + 1}")
            print("\n".join(lines[i:end + 1]))
            found += 1
    if not found:
        print("не найдено")


def cmd_where(name, limit):
    n = 0
    for p in files():
        for i, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines()):
            if name in line:
                print(f"{p.relative_to(ROOT)}:{i + 1}: {line.strip()[:160]}")
                n += 1
                if n >= limit:
                    return


if __name__ == "__main__":
    # Консоль Windows по умолчанию в cp1251: битые байты исходников роняли печать.
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    a = sys.argv[1:]
    opt = lambda k, d=None: a[a.index(k) + 1] if k in a else d
    # Постоянный клон — в корне игры рядом с `engine/` (не в каком-либо репозитории).
    clone = opt("--root") or os.environ.get("RETRUXX") or str(Path(__file__).resolve().parents[2] / "retruxxextra")
    if not Path(clone, "lib").is_dir():
        sys.exit(f"нет клона retruxxextra в {clone}: git clone https://github.com/DeusExMachinaOrg/retruxxextra в корень игры")
    ROOT = Path(clone) / "lib"
    if a[0] == "fn":
        cmd_fn(a[1], opt("--file"))
    elif a[0] == "where":
        cmd_where(a[1], int(opt("--max", 25)))
