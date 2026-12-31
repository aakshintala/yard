"""Read ordinary-app measurement lines without inventing missing figures.

The producer writes one JSON object per figure, prefixed by ``yard-app-measure ``.
A duplicate, malformed, non-finite or negative value invalidates that figure.
"""

import json
import math
import statistics

PREFIX = "yard-app-measure "


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def figures(log, expected):
    """Return each expected figure's value, or None when it cannot be trusted."""
    values = {name: [] for name in expected}
    malformed = False
    for line in log.splitlines():
        if not line.startswith(PREFIX):
            continue
        try:
            item = json.loads(line[len(PREFIX):], object_pairs_hook=unique_object)
            name = item["figure"]
            value = item["value"]
            if not isinstance(name, str):
                raise ValueError("invalid figure")
            if name not in values:
                continue
            if item.get("signal") != "frame_drawn":
                raise ValueError("not a submission callback")
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise ValueError("invalid value")
            if not math.isfinite(value) or value < 0:
                raise ValueError("invalid value")
            values[name].append(value)
        except (ValueError, TypeError, KeyError, OverflowError):
            # An unidentified bad line could have been any expected figure.
            malformed = True
    return {name: entries[0] if not malformed and len(entries) == 1 else None
            for name, entries in values.items()}


def summary(runs, name):
    """A five-run median and slowest, or None if any run is unavailable."""
    samples = [run.get(name) for run in runs]
    if len(samples) != 5 or any(value is None for value in samples):
        return None
    return statistics.median(samples), max(samples)
