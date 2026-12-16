# rec.py <folder> <seconds>: 2 pictures per second of the main screen, only while the game is in front
import sys, time, os, ctypes
from ctypes import wintypes
from PIL import ImageGrab
out, secs = sys.argv[1], float(sys.argv[2]); os.makedirs(out, exist_ok=True)
u, k = ctypes.windll.user32, ctypes.windll.kernel32
u.SetProcessDPIAware()
def front():
    pid = wintypes.DWORD(); u.GetWindowThreadProcessId(u.GetForegroundWindow(), ctypes.byref(pid))
    h = k.OpenProcess(0x1000, False, pid.value)
    if not h: return ""
    b = ctypes.create_unicode_buffer(600); n = wintypes.DWORD(600)
    k.QueryFullProcessImageNameW(h, 0, b, ctypes.byref(n)); k.CloseHandle(h); return os.path.basename(b.value).lower()
end = time.time() + secs
while time.time() < end and not os.path.exists(os.path.join(out, "stop")):
    t = time.time()
    if front().startswith("ts4"):
        s = time.strftime("%H%M%S", time.localtime(t)) + "_%d" % (t % 1 * 10)
        ImageGrab.grab((0, 0, 2560, 1440)).resize((960, 540)).convert("RGB").save(os.path.join(out, s + ".jpg"), quality=80)
    time.sleep(max(0, 0.5 - (time.time() - t)))
