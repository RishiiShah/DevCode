"""Bound grader output so submitted code cannot exhaust the host through stdout."""
import os
import signal
import subprocess
import threading
import time

MAX_OUTPUT = 64 * 1024


def completed_with_marker(command, marker, timeout, **kwargs):
    proc = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            start_new_session=os.name == "posix", **kwargs)
    output = bytearray()
    overflow = threading.Event()

    def stop():
        try:
            if os.name == "posix":
                os.killpg(proc.pid, signal.SIGKILL)
            else:
                proc.kill()
        except ProcessLookupError:
            pass

    def collect():
        while chunk := proc.stdout.read(8192):
            if len(output) + len(chunk) > MAX_OUTPUT:
                overflow.set()
                stop()
                return
            output.extend(chunk)

    reader = threading.Thread(target=collect, daemon=True)
    reader.start()
    deadline = time.monotonic() + timeout
    try:
        proc.wait(timeout=timeout)
        reader.join(max(0, deadline - time.monotonic()))
        if reader.is_alive():
            stop()
            reader.join(1)
            return False
        return proc.returncode == 0 and not overflow.is_set() and marker.encode() in output.splitlines()
    except subprocess.TimeoutExpired:
        stop()
        proc.wait()
        reader.join(1)
        return False
    finally:
        proc.stdout.close()
