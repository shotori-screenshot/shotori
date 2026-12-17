"""Check the RFC book's navigation and explicit Rust source inventory."""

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
        for tree in ("src", "tools")
        for path in (root / tree).rglob("*.rs")
    }
    for path in sorted(sources | index.keys()):
        if path not in sources:
            yield f"Stale entry in sources.md: {path}"
        elif index[path] != 1:
            yield f"Expected one sources.md entry for {path}, found {index[path]}"


if __name__ == "__main__":
    errors = list(check(ROOT, BOOK))
    if errors:
        raise SystemExit("\n".join(errors))
