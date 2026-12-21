"""Copy binary fixtures from an eikogram/eikogram-cgm-testsuite checkout into libFuzzer's corpus."""

import argparse
import hashlib
from pathlib import Path
import shutil


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("testsuite", type=Path)
    parser.add_argument(
        "--destination", type=Path,
        default=Path(__file__).resolve().parent / "corpus" / "binary",
    )
    args = parser.parse_args()
    corpus = args.testsuite / "corpus"
    fixtures = sorted(path for path in corpus.rglob("*.cgm") if path.is_file())
    if not fixtures:
        parser.error(f"no .cgm fixtures found under {corpus}")
    args.destination.mkdir(parents=True, exist_ok=True)
    for fixture in fixtures:
        # Flat, stable names avoid basename collisions across corpus directories.
        relative = fixture.relative_to(corpus).as_posix()
        name = "testsuite-" + hashlib.sha256(relative.encode("utf-8")).hexdigest()
        shutil.copyfile(fixture, args.destination / name)
    print(f"Seeded {len(fixtures)} binary fixtures into {args.destination}")


if __name__ == "__main__":
    main()
