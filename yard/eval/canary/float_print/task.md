Write `solution.py` in this directory, Python 3, standard library only. It defines `format_float(x: float) -> str`: the shortest decimal digits that read back as exactly `x` (as `repr` chooses them), written in plain positional notation, never with an exponent.

- A value with no fractional part ends in `.0`: `format_float(1e16)` is `'10000000000000000.0'`.
- A small value is written out in full: `format_float(1.5e-7)` is `'0.00000015'`.
- Negative zero is `'-0.0'`; NaN is `'nan'`; the infinities are `'inf'` and `'-inf'`.

Check it with a few cases of your own, then stop.
