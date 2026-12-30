"""Called by demo.sh after the authenticated Web API sets the pair to 30/15."""
import json
import os
import pty
import select
import subprocess
import sys
import termios
import time


binary, path = sys.argv[1:]
assert os.environ.get("SPLITTUN_SOCKET") == path and path != "/run/splittun.sock"
status = json.loads(subprocess.check_output([binary, "status"], timeout=10))
assert status["mode"] == "demo" and status["revision"] == 1 and not status["active"]
master, slave = pty.openpty()
termios.tcsetwinsize(slave, (12, 40))
proc = subprocess.Popen(
    [binary, "--lang", "en", "tui"], stdin=slave, stdout=slave, stderr=slave,
    env=dict(os.environ, TERM="xterm"),
)
os.close(slave)


def expect(*texts):
    data = b""
    deadline = time.monotonic() + 10
    while not all(text.encode() in data for text in texts):
        assert select.select([master], [], [], max(0, deadline - time.monotonic()))[0], texts
        data += os.read(master, 16384)


try:
    expect("m monitor")
    os.write(master, b"m")
    expect("Monitoring is off")
    os.write(master, b"f")
    expect("[30]", "[15]")
    os.write(master, b"45\t20\r")
    expect("Enter save")
    os.write(master, b"\r")
    expect("Timers saved", "Hold 45s", "stability 20s")
    os.write(master, b"q")
    expect("Monitoring is off")
    os.write(master, b"q")
    expect("m monitor")
    os.write(master, b"q")
    assert proc.wait(timeout=5) == 0
finally:
    if proc.poll() is None:
        proc.kill()
        proc.wait()
    os.close(master)
