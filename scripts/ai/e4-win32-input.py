"""E4 physical keyboard/mouse injector for Windows native windows.

Uses user32 SendInput with hardware scan codes (KEYEVENTF_SCANCODE) so events
arrive through the real Win32 input queue, not through any engine API.
Only used by scripts/ai/e4-runner-interaction.mjs for E4 evidence collection.
"""

import ctypes
import json
import sys
import time
from ctypes import wintypes

u32 = ctypes.windll.user32

VK = {
    "alt": 0x12,
    "a": 0x41,
    "d": 0x44,
    "r": 0x52,
    "k": 0x4B,
    "l": 0x4C,
    "space": 0x20,
    "f2": 0x71,
    "f4": 0x73,
    "f5": 0x74,
    "escape": 0x1B,
    "left": 0x25,
    "up": 0x26,
    "right": 0x27,
    "down": 0x28,
}


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [
        ("wVk", wintypes.WORD),
        ("wScan", wintypes.WORD),
        ("dwFlags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ctypes.c_size_t),
    ]


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [
        ("dx", wintypes.LONG),
        ("dy", wintypes.LONG),
        ("mouseData", wintypes.DWORD),
        ("dwFlags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ctypes.c_size_t),
    ]


class HARDWAREINPUT(ctypes.Structure):
    _fields_ = [("uMsg", wintypes.DWORD), ("wParamL", wintypes.WORD), ("wParamH", wintypes.WORD)]


class INPUTUNION(ctypes.Union):
    _fields_ = [("ki", KEYBDINPUT), ("mi", MOUSEINPUT), ("hi", HARDWAREINPUT)]


class INPUT(ctypes.Structure):
    _anonymous_ = ("u",)
    _fields_ = [("type", wintypes.DWORD), ("u", INPUTUNION)]


SZ = ctypes.sizeof(INPUT)
assert SZ == 40, f"unexpected Win32 INPUT size: {SZ}"


def send_key(vk, down):
    scan = u32.MapVirtualKeyW(vk, 0)
    flags = 0x0008 | (0 if down else 0x0002)  # KEYEVENTF_SCANCODE, KEYEVENTF_KEYUP
    inp = INPUT(type=1, ki=KEYBDINPUT(wScan=scan, dwFlags=flags))
    return u32.SendInput(1, (INPUT * 1)(inp), SZ)


def send_mouse(flags, dx=0, dy=0):
    inp = INPUT(type=0, mi=MOUSEINPUT(dx=dx, dy=dy, dwFlags=flags))
    return u32.SendInput(1, (INPUT * 1)(inp), SZ)


def focus(hwnd):
    # SW_RESTORE, HWND_TOPMOST, SWP_NOMOVE|SWP_NOSIZE|SWP_SHOWWINDOW
    u32.ShowWindow(hwnd, 9)
    u32.SetWindowPos(hwnd, -1, 0, 0, 0, 0, 0x0002 | 0x0001 | 0x0040)
    u32.BringWindowToTop(hwnd)
    # An Alt tap unlocks foreground activation for background processes.
    send_key(VK["alt"], True)
    time.sleep(0.02)
    send_key(VK["alt"], False)
    u32.SetForegroundWindow(hwnd)
    time.sleep(0.08)
    return u32.GetForegroundWindow() == hwnd and not u32.IsIconic(hwnd)


def main():
    spec = json.loads(sys.argv[1])
    hwnd = u32.FindWindowW(None, spec["window_title"])
    if not hwnd:
        raise RuntimeError(f"window not found: {spec['window_title']}")
    log = []
    for action in spec["actions"]:
        kind = action["op"]
        if kind == "focus":
            ok = focus(hwnd)
            log.append({"op": kind, "ok": ok, "fg": u32.GetForegroundWindow(), "iconic": bool(u32.IsIconic(hwnd))})
        elif kind == "tap":
            vk = VK[action["key"]]
            hold = float(action.get("hold", 0.05))
            sent = send_key(vk, True)
            time.sleep(hold)
            sent += send_key(vk, False)
            log.append({"op": kind, "key": action["key"], "sent": sent})
        elif kind in ("key_down", "key_up"):
            vk = VK[action["key"]]
            sent = send_key(vk, kind == "key_down")
            log.append({"op": kind, "key": action["key"], "sent": sent})
        elif kind == "click":
            ok = focus(hwnd)
            x, y = int(action.get("x", 640)), int(action.get("y", 360))
            u32.SetCursorPos(x, y)
            time.sleep(0.05)
            sent = send_mouse(0x0002)
            time.sleep(0.04)
            sent += send_mouse(0x0004)
            log.append({"op": kind, "x": x, "y": y, "sent": sent, "focus_ok": ok})
        elif kind == "wait":
            time.sleep(float(action["seconds"]))
            log.append({"op": kind, "seconds": action["seconds"]})
        else:
            raise RuntimeError(f"unknown op: {kind}")
        if action.get("sync_focus", False):
            focus(hwnd)
    print(json.dumps({"hwnd": hwnd, "input_struct_size": SZ, "actions": log}))


if __name__ == "__main__":
    main()
