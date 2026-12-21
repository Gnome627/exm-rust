"""Создать один раз или проверить отдельную копию ресурсов для интеграционных тестов."""
import argparse
import hashlib
import shutil
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1] / "target/test-snapshot-v1"


def fingerprint(data):
    digest = hashlib.sha256()
    for path in sorted(data.rglob("*")):
        if path.is_file():
            digest.update(path.relative_to(data).as_posix().encode() + b"\0")
            file_hash = hashlib.sha256()
            with path.open("rb") as stream:
                for block in iter(lambda: stream.read(1024 * 1024), b""):
                    file_hash.update(block)
            digest.update(file_hash.digest())
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("game", nargs="?", type=Path, help="корень эталонной установки при первом копировании")
    args = parser.parse_args()
    marker = ROOT / "snapshot.sha256"
    if args.game:
        source = (args.game / "data").resolve(strict=True)
        if ROOT.is_relative_to(source) or not (source / "maps").is_dir():
            parser.error("нужна установка с data/maps вне папки снимка")
        if ROOT.exists():
            parser.error("снимок уже существует, перезапись запрещена")
        # Только ресурсы, без сохранений, профилей и настроек локальной сборки.
        skip = {"profiles", "exm_config.xml", "mod_manifest.yaml", "config.cfg_"}
        shutil.copytree(source, ROOT / "data", ignore=lambda folder, names:
                        [n for n in names if n.lower() in skip] if Path(folder) == source else [])
        marker.write_text(fingerprint(ROOT / "data"), encoding="ascii")
    elif not marker.exists() or marker.read_text(encoding="ascii") != fingerprint(ROOT / "data"):
        parser.error("снимок отсутствует или изменён")
    print(marker.read_text(encoding="ascii"))


if __name__ == "__main__":
    main()
