#!/usr/bin/env python3
"""Run the installed inspection viewer on a connected iPhone; never uninstall it."""
import argparse
import json
import subprocess

from measure_viewer_mac import PREFIX, figure, report, report_scroll

PHONE_SIGNAL = "ui_frame_poll"


def memory(output):
    """Exactly one positive integer byte count is a measurement."""
    values = []
    for line in output.splitlines():
        if not line.startswith(PREFIX):
            continue
        try:
            event = json.loads(line[len(PREFIX):])
            if not isinstance(event, dict):
                return None
            if event.get("event") == "memory":
                value = event.get("bytes")
                if type(value) is not int or value <= 0:
                    return None
                values.append(value)
        except (ValueError, TypeError):
            return None
    return values[0] if len(values) == 1 else None


def launch(device, bundle, count, start):
    env = {"YARD_PAGE_COUNT": str(count), "YARD_PAGE_START": str(start),
           "YARD_PAGE_MEASURE": "1"}
    command = ["xcrun", "devicectl", "device", "process", "launch", "--device", device,
               "--terminate-existing", "--console", "--environment-variables", json.dumps(env),
               bundle, "--", "--show-page-samples"]
    try:
        result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                timeout=25, check=False)
        output = result.stdout.decode("utf-8", errors="replace")
        # A normal exit before the observation window is not a measurement either.
        return None, f"launch failed or viewer exited (status {result.returncode}): {output}"
    except subprocess.TimeoutExpired as error:
        output = (error.stdout or b"").decode("utf-8", errors="replace")
        if PREFIX not in output:
            return None, f"launch timed out or produced no measurement logs (phone may be locked): {output}"
        return output, None
    except OSError as error:
        return None, f"launch failed: {error}"


def run_case(device, bundle, label, count, start=0):
    print(f"\n{label}:")
    output, error = launch(device, bundle, count, start)
    if error:
        print(f"{label}: unmeasured; {error}")
        return None, ""
    print(output, end="" if output.endswith("\n") else "\n")
    rss = memory(output)
    print(f"{label} RSS: {rss} bytes" if rss is not None else
          f"{label} RSS: unmeasured; missing or invalid memory log.")
    return rss, output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", help="devicectl device identifier")
    parser.add_argument("bundle", help="installed app bundle identifier")
    parser.add_argument("--with-pages-bytes", type=int, help="measured download size")
    parser.add_argument("--without-pages-bytes", type=int, help="measured download size")
    parser.add_argument("--size-method", help="how both builds and download sizes were made")
    args = parser.parse_args()
    size_fields = (args.with_pages_bytes, args.without_pages_bytes, args.size_method)
    if any(value is not None for value in size_fields) and (
            args.with_pages_bytes is None or args.with_pages_bytes <= 0
            or args.without_pages_bytes is None or args.without_pages_bytes <= 0
            or not args.size_method or not args.size_method.strip()):
        parser.error("give both positive download sizes and the method, or none")
    print("Page viewer release measurement; iPhone", args.device)
    print("Separate processes; RSS at 15 seconds. First draw ends at on_ready; scroll measures "
          "time from frame to frame on the UI thread, not what reached the screen.")
    for start, name in enumerate(("report.json", "spending.json")):
        _, output = run_case(args.device, args.bundle, name, 1, start)
        report(f"First draw {name}", figure(output, "first_draw", PHONE_SIGNAL), 100.0, PHONE_SIGNAL)
    empty, empty_output = run_case(args.device, args.bundle, "zero pages", 0)
    ten, ten_output = run_case(args.device, args.bundle, "ten pages", 10)
    scroll = figure(ten_output, "scroll", PHONE_SIGNAL)
    report_scroll(scroll, PHONE_SIGNAL)
    if (empty is not None and ten is not None and figure(empty_output, "first_draw", PHONE_SIGNAL) is not None
            and scroll is not None and not scroll["disturbed"]):
        delta = ten - empty
        print(f"Ten minus zero RSS: {delta} bytes; 30 MB (decimal) target: "
              f"{'hit' if 0 <= delta <= 30_000_000 else 'miss'}.")
    else:
        print("Ten minus zero RSS target: unmeasured; missing RSS or completed undisturbed draw/scroll logs.")
    if args.with_pages_bytes is None:
        print("Download size added by pages: unmeasured; comparable exports not supplied.")
    else:
        print(f"Download size with pages: {args.with_pages_bytes} bytes; without pages: "
              f"{args.without_pages_bytes} bytes; added: {args.with_pages_bytes - args.without_pages_bytes} bytes.")
        print(f"Download size method: {args.size_method}")


if __name__ == "__main__":
    main()
