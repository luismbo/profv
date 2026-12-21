"""Fill the page's <!-- NAME --> places with the files of the same name in a
folder: HTML and JSON as they are, text escaped."""

import html
import pathlib
import re
import sys

page, folder = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])


def fill(match):
    path = folder / match.group(1)
    text = path.read_text().rstrip("\n")
    return text if path.suffix in (".html", ".json") else html.escape(text)


sys.stdout.write(re.sub(r"<!-- ([\w.-]+\.(?:html|json|txt)) -->", fill, page.read_text()))
