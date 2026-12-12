#!/usr/bin/env python3
"""The website in Jantar's eight languages.

The pages are written in English in site/. Every piece of text in them (a paragraph, a
heading, a table cell, an alt or aria-label) gets an id from its English wording, and
site/i18n/<lang>.json maps those ids to the translation. A changed English text gets a
new id, so its translations show up as missing until they are written again.

    tools/site-langs.py build OUT        write the English pages and their translations
                                         (OUT/<lang>/) with the language menu, into OUT
    tools/site-langs.py missing LANG     the texts LANG lacks, as JSON (id: English)
    tools/site-langs.py check            exit 1 when a translation is missing or unused

A translation of "=" keeps the English text; site/i18n/keep.json lists the ids that every
language keeps (names, numbers, keys).
Pages mark two places for the language blocks: <!-- langs:head --><!-- /langs --> in the
head (alternate links, and on the English pages the first visit's redirect to the
browser's language) and <!-- langs:menu --><!-- /langs --> in the header (the menu).
"""

import hashlib
import html.parser
import json
import re
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parent.parent / "site"
I18N = SITE / "i18n"
# The interface's languages, English first: (code, its own name).
LANGS = [
    ("en", "English"),
    ("pl", "Polski"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("lt", "Lietuvių"),
    ("lv", "Latviešu"),
    ("et", "Eesti"),
    ("nb", "Norsk bokmål"),
    ("fr", "Français"),
]
MENU_LABEL = {
    "en": "Language",
    "pl": "Język",
    "de": "Sprache",
    "es": "Idioma",
    "lt": "Kalba",
    "lv": "Valoda",
    "et": "Keel",
    "nb": "Språk",
    "fr": "Langue",
}
# Elements that stay inside a piece of text; any other element ends it.
INLINE = {"a", "em", "strong", "code", "kbd", "br", "abbr", "sup", "sub", "time"}
# Elements whose content is never translated.
VERBATIM = {"pre", "script", "style"}
ATTRS = ("alt", "aria-label", "title")
BLOCK = re.compile(r"(<!-- langs:(head|menu) -->)(.*?)(<!-- /langs -->)", re.S)
# Shared files at the site's root, linked from a translated page one folder down.
ASSET = re.compile(r'((?:src|href)=")(img/|fonts/|style\.css|site\.js|jantar\.asc|jantar\.gpg)')

# English pages only: on the first visit (no language chosen in the menu yet) go to the
# page in the browser's language. Choosing English in the menu stops it.
REDIRECT = (
    '<script>(function(){try{if(localStorage.getItem("jantar-lang"))return;'
    "var t=[%s];for(var l of navigator.languages||[navigator.language]){"
    'var c=String(l).toLowerCase().split("-")[0];if(c==="no"||c==="nn")c="nb";'
    'if(c==="en")return;if(t.indexOf(c)>=0){'
    'location.replace(c+"/"+location.pathname.split("/").pop()+location.hash);return}}'
    "}catch(e){}})()</script>"
)


def norm(text: str) -> str:
    return " ".join(text.split())


def text_id(text: str) -> str:
    return hashlib.sha1(norm(text).encode()).hexdigest()[:8]


class Pieces(html.parser.HTMLParser):
    """Rebuilds a page piece by piece, passing every text through `tr` (None: collect)."""

    def __init__(self, tr):
        super().__init__(convert_charrefs=False)
        self.tr = tr
        self.out = []
        self.run = []  # raw pieces of the current text
        self.verbatim = 0
        self.links_apart = 0  # inside <nav> or .actions: each link is a text of its own
        self.found = {}  # id -> English

    def text(self, english: str) -> str:
        key = text_id(english)
        self.found.setdefault(key, norm(english))
        if self.tr is None:
            return english
        got = self.tr(key)
        return english if got is None or got == "=" else got

    def flush(self):
        raw = "".join(self.run)
        self.run = []
        # Nothing to translate: no words outside <code>.
        if not re.search(r"[A-Za-z]", re.sub(r"<code>.*?</code>|<[^>]*>|&\w+;", "", raw, flags=re.S)):
            self.out.append(raw)
            return
        lead = raw[: len(raw) - len(raw.lstrip())]
        trail = raw[len(raw.rstrip()) :]
        self.out.append(lead + self.text(raw.strip()) + trail)

    def attrs(self, raw: str) -> str:
        def sub(m):
            value = m.group(2)
            if not re.search(r"[A-Za-z]", value):
                return m.group(0)
            return f'{m.group(1)}="{self.text(value)}"'

        raw = re.sub(r'\b(%s)="([^"]*)"' % "|".join(ATTRS), sub, raw)
        if raw.startswith("<meta") and 'name="description"' in raw:
            raw = re.sub(r'content="([^"]*)"', lambda m: f'content="{self.text(m.group(1))}"', raw)
        return raw

    def piece(self, raw: str, inline: bool):
        if self.verbatim:
            self.out.append(raw)
        elif inline:
            self.run.append(raw)
        else:
            self.flush()
            self.out.append(raw)

    def inline(self, tag):
        return tag in INLINE and not (tag == "a" and self.links_apart)

    def handle_starttag(self, tag, attrs):
        raw = self.get_starttag_text()
        if tag == "nav" or 'class="actions"' in raw:
            self.links_apart += 1
            self.apart_tag = tag
        self.piece(raw if self.verbatim else self.attrs(raw), self.inline(tag))
        if tag in VERBATIM:
            self.verbatim += 1

    def handle_startendtag(self, tag, attrs):
        raw = self.get_starttag_text()
        self.piece(raw if self.verbatim else self.attrs(raw), self.inline(tag))

    def handle_endtag(self, tag):
        if tag in VERBATIM:
            self.verbatim -= 1
        self.piece(f"</{tag}>", self.inline(tag))
        if self.links_apart and tag == self.apart_tag:
            self.links_apart -= 1

    def handle_data(self, data):
        if self.verbatim:
            self.out.append(data)
        else:
            self.run.append(data)

    def handle_entityref(self, name):
        self.handle_data(f"&{name};")

    def handle_charref(self, name):
        self.handle_data(f"&#{name};")

    def handle_comment(self, data):
        self.piece(f"<!--{data}-->", False)

    def handle_decl(self, decl):
        self.piece(f"<!{decl}>", False)

    def close(self):
        super().close()
        self.flush()
        return "".join(self.out)


def pages():
    return sorted(SITE.glob("*.html"))


def page_text(page: Path) -> str:
    """The English page without its language blocks' content."""
    return BLOCK.sub(lambda m: m.group(1) + m.group(4), page.read_text())


def translate(page: Path, tr):
    parser = Pieces(tr)
    parser.feed(page_text(page))
    return parser.close(), parser.found


def load(lang: str) -> dict:
    """The translations of `lang`, with the texts every language keeps (keep.json)."""
    path = I18N / f"{lang}.json"
    table = json.loads(path.read_text()) if path.exists() else {}
    keep = I18N / "keep.json"
    if keep.exists():
        table.update({k: "=" for k in json.loads(keep.read_text())})
    return table


def href(page: str, lang: str, here: str) -> str:
    """Relative link from `page` in language `here` to the same page in `lang`."""
    up = "" if here == "en" else "../"
    folder = "" if lang == "en" else lang + "/"
    name = "" if page == "index.html" else page
    return (up + folder + name) or "./"


def head(page: str, here: str) -> str:
    path = "" if page == "index.html" else page
    lines = [
        f'<link rel="alternate" hreflang="{code}" href="@BASE_URL@/'
        + ("" if code == "en" else code + "/")
        + f'{path}">'
        for code, _ in LANGS
    ]
    lines.append(f'<link rel="alternate" hreflang="x-default" href="@BASE_URL@/{path}">')
    if here == "en":
        lines.append(REDIRECT % ",".join(f'"{c}"' for c, _ in LANGS if c != "en"))
    return "\n" + "\n".join(lines) + "\n"


def menu(page: str, here: str) -> str:
    items = []
    for code, name in LANGS:
        current = ' aria-current="true"' if code == here else ""
        items.append(
            f'      <li><a href="{href(page, code, here)}" hreflang="{code}" lang="{code}"'
            f' data-lang="{code}"{current}>{name}</a></li>'
        )
    return (
        f'\n  <details class="lang">\n    <summary aria-label="{MENU_LABEL[here]}">'
        f"{here.upper()}</summary>\n    <ul>\n" + "\n".join(items) + "\n    </ul>\n  </details>\n  "
    )


def build(out: Path) -> int:
    missing = 0
    for code, _ in LANGS:
        table = {} if code == "en" else load(code)
        folder = out if code == "en" else out / code
        folder.mkdir(parents=True, exist_ok=True)
        for page in pages():
            if code == "en":
                text = page_text(page)
            else:
                text, found = translate(page, table.get)
                missing += sum(1 for k in found if k not in table)
                text = text.replace('<html lang="en">', f'<html lang="{code}">', 1)
                text = ASSET.sub(r"\1../\2", text)
            text = BLOCK.sub(
                lambda m: m.group(1)
                + (head(page.name, code) if m.group(2) == "head" else menu(page.name, code))
                + m.group(4),
                text,
            )
            (folder / page.name).write_text(text)
    if missing:
        print(f"site-langs: {missing} texts not translated (English shown)", file=sys.stderr)
    return 0


def english() -> dict:
    found = {}
    for page in pages():
        found.update(translate(page, None)[1])
    return found


def main() -> int:
    args = sys.argv[1:]
    if len(args) == 2 and args[0] == "build":
        return build(Path(args[1]))
    if len(args) == 2 and args[0] == "missing":
        table = load(args[1])
        todo = {k: v for k, v in english().items() if k not in table}
        print(json.dumps(todo, ensure_ascii=False, indent=1))
        return 0
    if args == ["check"]:
        found = english()
        bad = 0
        for code, _ in LANGS[1:]:
            table = load(code)
            if not (I18N / f"{code}.json").exists():
                table = {}
            lack = [k for k in found if k not in table]
            extra = [k for k in table if k not in found]
            if lack or extra:
                bad += 1
                print(f"{code}: {len(lack)} missing, {len(extra)} unused", file=sys.stderr)
        return 1 if bad else 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
