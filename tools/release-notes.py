#!/usr/bin/env python3
"""Release notes in Markdown from the website's changelog (site/changelog.html).

    tools/release-notes.py VERSION [PREVIOUS_TAG]

Prints the section of VERSION (e.g. 0.12.0) as Markdown, then how to install it and,
with PREVIOUS_TAG, a link to the full list of commits. Exits 1 if the changelog has no
section for VERSION.
"""
import html
import re
import sys
from pathlib import Path

SITE = "https://spidero.github.io/jantar/"
REPO = "https://github.com/spidero/jantar"


def section(page: str, version: str) -> str:
    m = re.search(r'<section id="v' + re.escape(version) + r'".*?</section>', page, re.S)
    if not m:
        raise SystemExit(f"site/changelog.html has no section for {version}")
    return m.group(0)


def inline(text: str) -> str:
    """Inline HTML to Markdown: links (made absolute), bold, italics, code."""
    def link(m):
        href, label = m.group(1), m.group(2)
        if not re.match(r"[a-z]+:", href):
            href = SITE + href
        return f"[{label}]({href})"

    text = re.sub(r'<a href="([^"]+)"[^>]*>(.*?)</a>', link, text, flags=re.S)
    text = re.sub(r"</?(strong|b)>", "**", text)
    text = re.sub(r"</?(em|i)>", "*", text)
    text = re.sub(r"</?code>", "`", text)
    text = re.sub(r"<[^>]+>", "", text)
    return re.sub(r"\s+", " ", html.unescape(text)).strip()


def markdown(sec: str) -> str:
    out = []
    for m in re.finditer(r"<h3[^>]*>(.*?)</h3>|<li>(.*?)</li>|<p>(.*?)</p>", sec, re.S):
        h3, li, p = m.groups()
        if h3 is not None:
            if out:
                out.append("")
            out.append(f"### {inline(h3)}")
            out.append("")
        elif li is not None:
            out.append(f"- {inline(li)}")
        else:
            out.extend([inline(p), ""])
    return "\n".join(out).strip()


def main() -> None:
    if len(sys.argv) not in (2, 3):
        raise SystemExit(__doc__)
    version = sys.argv[1].removeprefix("v")
    page = (Path(__file__).resolve().parent.parent / "site/changelog.html").read_text()
    notes = [markdown(section(page, version)), ""]
    notes += [
        "### Install",
        "",
        f"Ubuntu, Debian, Armbian, Fedora and Arch Linux: add the signed repository as shown on the "
        f"[install page]({SITE}install.html) and install `jantar`; an installed Jantar updates with the system.",
        "",
    ]
    if tuple(map(int, version.split("."))) >= (0, 12, 0):
        notes += [
            f"The live image (`jantar-live-{version}-amd64.iso`, attached below about an hour after the release) "
            "runs Jantar from a USB stick without installing.",
            "",
        ]
    if len(sys.argv) == 3:
        notes.append(f"**Full list of commits:** {REPO}/compare/{sys.argv[2]}...v{version}")
    print("\n".join(notes).rstrip())


if __name__ == "__main__":
    main()
