Write `solution.py` in this directory, Python 3, standard library only, without the `json` module. It defines `unescape(body: str) -> str`, which decodes the body of a JSON string literal (the text between its quotes) into the string it stands for.

- `\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r` and `\t` decode as JSON defines them.
- `\uXXXX` (four hex digits, either case) decodes to that code unit; a high surrogate followed by `\u` and a low surrogate decodes to the one character the pair stands for.
- Raise `ValueError` for any other escape, a `\u` with fewer than four hex digits, a lone surrogate, a backslash at the end, and an unescaped control character (below U+0020).

Examples: `unescape(r'a\"b')` is `'a"b'`; `unescape(r'€')` is `'€'`. Check it with a few cases of your own, then stop.
