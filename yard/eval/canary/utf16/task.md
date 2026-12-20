Write `solution.py` in this directory, Python 3, standard library only, without the `codecs` module or `str.encode`/`bytes.decode` for UTF-16. It defines two functions:

- `to_utf16(s: str) -> list[int]`: the string's UTF-16 code units, a character above U+FFFF as its surrogate pair. `to_utf16('a😀')` is `[0x61, 0xD83D, 0xDE00]`.
- `from_utf16(units: list[int]) -> str`: the inverse. Raise `ValueError` on a lone or unpaired surrogate, in any position.

Check it with a few cases of your own, then stop.
