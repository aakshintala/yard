"""Write the files yardd sends, from standard input, for a setup step of a
rented lane host (docs/design/machines.md, "First-time setup").

    python3 -I unpack.py <folder> <file>...

Standard input is the files' texts, as one JSON list in the order of the names.
The folder is made again, root's alone. Nothing is printed.
"""

import json
import os
import shutil
import sys

folder, *names = sys.argv[1:]
texts = json.load(sys.stdin)
if len(texts) != len(names):
    sys.exit("unpack: the files do not match their names")
os.umask(0o077)
shutil.rmtree(folder, ignore_errors=True)
os.makedirs(folder, 0o700)
for name, text in zip(names, texts):
    path = os.path.join(folder, name)
    os.makedirs(os.path.dirname(path), 0o700, exist_ok=True)
    with open(path, "x", encoding="utf-8") as output:
        output.write(text)
