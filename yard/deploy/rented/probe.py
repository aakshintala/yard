"""Try TCP connections from a rented lane host, for its setup step `network`
(docs/design/machines.md, "What the machine may reach").

    python3 -I probe.py <address> <port>...

Prints one word for each port, on one line: `connected`, `refused`, `timed-out`
or `other`. Only a timeout shows that the network's rules blocked it.
"""

import socket
import sys

address, *ports = sys.argv[1:]


def probe(port):
    try:
        socket.create_connection((address, int(port)), timeout=8).close()
    except TimeoutError:
        return "timed-out"
    except ConnectionRefusedError:
        return "refused"
    except OSError:
        return "other"
    return "connected"


print(*map(probe, ports))
