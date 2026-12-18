"""Check the RFC book's navigation and explicit Rust source inventory."""

import argparse
from collections import Counter
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
BOOK = ROOT / "docs/rfc/src"
LINK = re.compile(r"\[[^\]]+\]\(([^)#]+\.md)(?:#[^)]*)?\)")
ROW = re.compile(r"^\| `([^`]+\.rs)` \| \[([^\]]+)\]\(([^)]+)\) \|$", re.M)


def check(root, book):
    pages = {
        path.relative_to(book).as_posix(): path.read_text(encoding="utf-8")
        for path in book.rglob("*.md")
    }
    summary = pages.pop("SUMMARY.md")
    chapters = Counter(LINK.findall(summary))
    for page in sorted(chapters.keys() | pages.keys()):
        if page not in pages:
            yield f"Missing chapter: {page}"
        elif chapters[page] != 1:
            yield f"Expected one SUMMARY entry for {page}, found {chapters[page]}"
    files = {(book / page).resolve() for page in pages}
    for page, body in pages.items():
        for link in LINK.findall(body):
            if "://" not in link and (book / page).parent.joinpath(link).resolve() not in files:
                yield f"{page}: broken chapter link to {link}"

    current = set(LINK.findall(summary.split("# Proposals")[0])) - {"index.md"}
    index = Counter()
    for path, title, chapter in ROW.findall(pages["sources.md"]):
        index[path] += 1
        if chapter not in current or not pages.get(chapter, "").startswith(f"# {title}\n"):
            yield f"{path}: expected a current chapter with heading '{title}' in {chapter}"

    sources = {
        path.relative_to(root).as_posix()
        for path in (root / "crates").rglob("*.rs")
    }
    for path in sorted(sources | index.keys()):
        if path not in sources:
            yield f"Stale entry in sources.md: {path}"
        elif index[path] != 1:
            yield f"Expected one sources.md entry for {path}, found {index[path]}"


def check_rendered(book, output):
    # A skipped preprocessor can leave a valid HTML book full of raw fences.
    for page in book.rglob("*.md"):
        if page.name == "SUMMARY.md":
            continue
        html = (output / page.relative_to(book).with_suffix(".html")).read_text(encoding="utf-8")
        source = page.read_text(encoding="utf-8")
        for kind, marker in (("d2", "data:image/svg+xml;base64,"), ("math", "<math ")):
            expected = len(re.findall(rf"^```{kind}[ \t]*$", source, re.M))
            if html.count(marker) != expected:
                yield f"{page.name}: expected {expected} rendered {kind} blocks"


def check_test_filters(book, listing):
    # libtest exits successfully for zero matches, including a renamed test.
    names = [line.removesuffix(": test") for line in listing.splitlines() if line.endswith(": test")]
    for page in book.rglob("*.md"):
        commands = re.findall(r"`cargo test (?:(?:--workspace|-p [a-z0-9_-]+) )?([a-zA-Z0-9_:]+)`", page.read_text(encoding="utf-8"))
        for pattern in commands:
            if not any(pattern in name for name in names):
                yield f"{page.name}: cargo test {pattern} matches no registered test"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rendered", action="store_true", help="also verify the built HTML")
    parser.add_argument("--test-list", type=Path, help="verify simple cargo test filters against libtest --list")
    args = parser.parse_args()
    errors = list(check(ROOT, BOOK))
    if args.rendered and not errors:
        errors.extend(check_rendered(BOOK, ROOT / "target/rfc"))
    if args.test_list:
        errors.extend(check_test_filters(BOOK, args.test_list.read_text(encoding="utf-8")))
    if errors:
        raise SystemExit("\n".join(errors))
