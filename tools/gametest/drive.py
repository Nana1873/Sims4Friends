# drive.py <log> <command file> exe args...: runs the launcher; every line appended to the command file is typed in
import sys, subprocess, time, os
log, cmds = sys.argv[1:3]
open(cmds, "w").close()
p = subprocess.Popen(sys.argv[3:], stdin=subprocess.PIPE, stdout=open(log, "wb"), stderr=subprocess.STDOUT)
pos = 0
while p.poll() is None:
    with open(cmds, "rb") as f:
        f.seek(pos); data = f.read(); pos += len(data)
    if data: p.stdin.write(data); p.stdin.flush()
    time.sleep(0.3)
