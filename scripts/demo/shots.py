# Desktop screenshots for the README: the desktop with the Store and project windows, tablet, phone; the dark Monolith theme and the light one. Run inside
# the Playwright container against the demo proxy (scripts/demo/demo_proxy.py): python3 shots.py http://host:7300 /out [language]. The UI language (en by
# default) is set both in the appearance (language) and as the context locale — the demo proxy serves events and news in it by Accept-Language.
import os, sys, time
from playwright.sync_api import sync_playwright

BASE = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:7300"

def install_key():
    """On a loopback address the core asks for the install key: read directly or through `sudo -n`; None when it cannot be
    read or BASE is not loopback — the requests go without it. Never printed."""
    import ipaddress, subprocess, urllib.parse
    host = urllib.parse.urlsplit(BASE).hostname or ""
    try: loop = host == "localhost" or ipaddress.ip_address(host).is_loopback
    except ValueError: loop = False
    if not loop: return None
    path = os.environ.get("CLOUDD_INTERNAL_KEY", "/var/lib/cloudos/internal.token")
    try:
        with open(path) as f: return f.read().strip() or None
    except OSError: pass
    try: r = subprocess.run(["sudo", "-n", "cat", path], capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.SubprocessError): return None
    return (r.stdout.strip() or None) if r.returncode == 0 else None
KEY = install_key()
KEYH = {"x-cloudos-internal": KEY} if KEY else {}
OUT = sys.argv[2] if len(sys.argv) > 2 else "."
LANG = sys.argv[3] if len(sys.argv) > 3 else "en"
LOCALE = {"en": "en-US", "ru": "ru-RU", "uk": "uk-UA", "es": "es-ES"}[LANG]
INIT = "localStorage.setItem('cloudos.firstrun', '1'); localStorage.setItem('cloudos.certwarn.until', '9999999999999');"

def appearance(mode, bg="monolith"):
    a = {"mode": mode, "accent": "#5B8CFF" if mode == "dark" else "#4F8EF7", "background": bg, "backgroundUrl": "", "backgroundBlur": 12, "textScale": 1, "density": "normal",
         "radius": "round", "font": "grotesk", "contrast": "normal", "reduceMotion": True, "transparency": True, "iconSize": "medium", "showWorkspaceIps": True, "taskbarPinned": False, "screensaver": 0, "surface": "glass", "language": LANG}
    return a

def prep(ctx, mode, widgets, windows):
    """widgets and windows are dictionaries per device class (desktop | tablet | phone): the localStorage keys cloudos.widgets.<class>, cloudos.windows.<class>."""
    import json
    js = INIT + f"localStorage.setItem('cloudos.appearance.v1', {json.dumps(json.dumps(appearance(mode)))});"
    js += "".join(f"localStorage.setItem('cloudos.widgets.{k}', {json.dumps(json.dumps(v))}); localStorage.setItem('cloudos.widgets.{k}.cleared', '1');" for k, v in widgets.items())
    js += "".join(f"localStorage.setItem('cloudos.windows.{k}', {json.dumps(json.dumps(v))});" for k, v in windows.items())
    ctx.add_init_script(js)
    # the page's own API requests carry the key too — only those to BASE, never another origin
    if KEY: ctx.route(BASE + "/api/**", lambda route: route.continue_(headers={**route.request.headers, **KEYH}))

SAVED = {}
def set_remote_appearance(pg, mode):
    """The appearance lives in the core (the source of truth), so it must be set there too; the original is remembered and restored at the end."""
    if "settings" not in SAVED:
        try: SAVED["settings"] = pg.request.get(BASE + "/api/settings/desktop", headers=KEYH).json()
        except Exception: SAVED["settings"] = None
    pg.request.put(BASE + "/api/settings/desktop", data={"appearance": appearance(mode)}, headers=KEYH)

def restore_remote_appearance(pg):
    s = SAVED.get("settings")
    if s is not None: pg.request.put(BASE + "/api/settings/desktop", data=s, headers=KEYH)

def settle(pg, ms=3500):
    pg.wait_for_selector(".taskbar, .mobile", timeout=30000); pg.wait_for_timeout(ms)

def shoot(pg, name):
    pg.screenshot(path=f"{OUT}/{name}.png"); print("shot", name)

with sync_playwright() as p:
    b = p.chromium.launch()
    # ---------------- desktop 1600×1000, dark: Store + the project card + widgets
    W, H = 1600, 1000
    widgets = [{"id": "w-monitor", "type": "monitor", "x": W - 452, "y": 18, "w": 432, "h": 296, "config": {"show": "all"}},
               {"id": "w-clock", "type": "clock", "x": W - 452, "y": 330, "w": 270, "h": 140, "config": {"tz": "", "seconds": False}},
               {"id": "w-news", "type": "news", "x": W - 452, "y": 486, "w": 432, "h": 420, "config": {"interval": 15, "images": False, "compact": True, "preset": "ai", "count": 5, "lang": "both"}}]
    wins = {"desktop": [
        {"id": "sys:store", "kind": "component", "title": "Store", "titleKey": "sys.store", "icon": "🛍️", "component": "store", "x": 60, "y": 48, "w": 1000, "h": 760, "z": 20, "minimized": False, "maximized": False},
        {"id": "project:alpha", "kind": "component", "title": "alpha", "icon": "🧩", "component": "project", "props": {"name": "alpha"}, "x": 420, "y": 250, "w": 720, "h": 560, "z": 21, "minimized": False, "maximized": False}]}
    ctx = b.new_context(locale=LOCALE, viewport={"width": W, "height": H}, device_scale_factor=2); prep(ctx, "dark", {"desktop": widgets}, wins); pg = ctx.new_page(); set_remote_appearance(pg, "dark")
    pg.goto(BASE + "/", wait_until="domcontentloaded"); settle(pg, 5000)
    shoot(pg, "desktop-dark"); ctx.close()

    # ---------------- desktop, light: Projects + Settings (window titles by dictionary keys)
    wins2 = {"desktop": [
        {"id": "sys:projects", "kind": "component", "title": "Projects", "titleKey": "sys.projects", "icon": "🗂️", "component": "projects", "x": 60, "y": 48, "w": 980, "h": 640, "z": 20, "minimized": False, "maximized": False},
        {"id": "sys:settings", "kind": "component", "title": "Settings", "titleKey": "sys.settings", "icon": "⚙️", "component": "settings", "x": 520, "y": 200, "w": 940, "h": 720, "z": 21, "minimized": False, "maximized": False}]}
    ctx = b.new_context(locale=LOCALE, viewport={"width": W, "height": H}, device_scale_factor=2); prep(ctx, "light", {"desktop": widgets[:2]}, wins2); pg = ctx.new_page(); set_remote_appearance(pg, "light")
    pg.goto(BASE + "/", wait_until="domcontentloaded"); settle(pg, 4500)
    shoot(pg, "desktop-light"); ctx.close()

    # ---------------- tablet 1024×1366 portrait
    tw = [{"id": "w-monitor", "type": "monitor", "x": 560, "y": 18, "w": 446, "h": 300, "config": {"show": "all"}},
          {"id": "w-clock", "type": "clock", "x": 560, "y": 334, "w": 270, "h": 140, "config": {"tz": "", "seconds": False}},
          {"id": "w-projects", "type": "projects", "x": 560, "y": 490, "w": 446, "h": 250, "config": {}}]
    twins = {"tablet": [{"id": "sys:store", "kind": "component", "title": "Store", "titleKey": "sys.store", "icon": "🛍️", "component": "store", "x": 24, "y": 560, "w": 976, "h": 740, "z": 20, "minimized": False, "maximized": False}]}
    ctx = b.new_context(locale=LOCALE, viewport={"width": 1024, "height": 1366}, device_scale_factor=2, has_touch=True); prep(ctx, "dark", {"tablet": tw}, twins); pg = ctx.new_page(); set_remote_appearance(pg, "dark")
    pg.goto(BASE + "/", wait_until="domcontentloaded"); settle(pg, 4500)
    shoot(pg, "tablet-dark"); ctx.close()

    # ---------------- phone 390×844: the home screen and the Store
    # window
    ctx = b.new_context(locale=LOCALE, viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
    prep(ctx, "dark", {"phone": [{"id": "w-monitor", "type": "monitor", "x": 0, "y": 0, "w": 360, "h": 260, "config": {"show": "all"}}]}, {"phone": []}); pg = ctx.new_page(); set_remote_appearance(pg, "dark")
    pg.goto(BASE + "/", wait_until="domcontentloaded"); settle(pg, 4000)
    shoot(pg, "phone-home")
    pg.locator(".mobile .tile", has_text="Store").first.click(); pg.wait_for_timeout(2500)
    shoot(pg, "phone-store"); restore_remote_appearance(pg); ctx.close()
    b.close()
