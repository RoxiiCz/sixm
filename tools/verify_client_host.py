# Verify final, post-scrub bytes. Never fetch a host or alter release artifacts.
import hashlib
import pathlib
import re
import sys

client, helper, pin = map(pathlib.Path, sys.argv[1:])
host = helper.read_bytes()
if hashlib.sha256(host).hexdigest() != pin.read_text().strip().lower():
    sys.exit("Host pin mismatch")
markers = re.findall(rb"SIXM-HOST-V1:([0-9]{10});", host)
if (host.count(b"SIXM-HOST-V") != 1 or len(markers) != 1
        or not 0 < int(markers[0]) <= 0xffffffff):
    sys.exit("Invalid host version")
if client.stat().st_size > 64 * 1024 * 1024 or host not in client.read_bytes():
    sys.exit("Client too large or pinned host not present verbatim")
