#!/usr/bin/env python3
"""Drives the real desktop window through WebDriver (Linux only: tauri-driver,
WebKitWebDriver, xclip). Run it with no network:  scripts/offline-ui-test.sh
Needs a debug build, which honors PDFX_TEST_SAVE_DIR instead of native save dialogs."""
import base64, json, os, shutil, subprocess, sys, time, urllib.request, zipfile

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
APP = os.path.join(ROOT, "target/debug/pdfx")
FIX = os.path.join(ROOT, "tests/fixtures")
SHOTS = os.environ.get("PDFX_SHOTS")
SAVE = os.environ["PDFX_TEST_SAVE_DIR"]
BASE = "http://127.0.0.1:4444"
results = []

def http(method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(BASE + path, data, {"Content-Type": "application/json"}, method=method)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(req, timeout=60) as r:
            return json.load(r)["value"]
    except urllib.error.HTTPError as e:
        raise AssertionError(f"{path.rsplit('/', 1)[-1]}: {e.read()[:300]!r}")

class App:
    def __init__(self, fixture):
        caps = {"tauri:options": {"application": APP, "args": [os.path.join(FIX, fixture)]}}
        self.id = http("POST", "/session", {"capabilities": {"alwaysMatch": caps}})["sessionId"]
    def __enter__(self):
        return self
    def __exit__(self, *_):
        http("DELETE", f"/session/{self.id}")
    def js(self, script, *args):
        return http("POST", f"/session/{self.id}/execute/sync", {"script": script, "args": list(args)})
    def wait(self, script, seconds=60):
        end = time.time() + seconds
        while time.time() < end:
            value = self.js(script)
            if value:
                return value
            time.sleep(0.1)
        raise AssertionError(f"timed out waiting for: {script}")
    def ready(self):
        self.wait("return document.body.dataset.ready === 'true'")
    def tab(self, name):
        self.js("[...document.querySelectorAll('#tabs button')].find(b => b.textContent === arguments[0]).click()", {"Attachments": "Files", "Metadata": "Info", "Other": "More"}.get(name, name))
    def button(self, text, scope="#panel"):
        self.js("[...document.querySelectorAll(arguments[0] + ' button')].find(b => b.textContent === arguments[1]).click()", scope, text)
    def panel(self):
        return self.js("return document.getElementById('panel').innerText")
    def key(self, value, ctrl=False):
        keys = []
        if ctrl:
            keys.append({"type": "keyDown", "value": ""})
        keys += [{"type": "keyDown", "value": value}, {"type": "keyUp", "value": value}]
        if ctrl:
            keys.append({"type": "keyUp", "value": ""})
        http("POST", f"/session/{self.id}/actions", {"actions": [{"type": "key", "id": "k", "actions": keys}]})
    def drag(self, x0, y0, x1, y1):
        """Drags inside a US Letter page, in PDF points."""
        zoom = self.js("return document.getElementById('sheet').offsetWidth / 612")
        self.js("document.getElementById('viewer').scrollTop = Math.max(0, arguments[0] - 60)", y0 * zoom)
        r = self.js("const r = document.getElementById('sheet').getBoundingClientRect(); return [r.left, r.top]")
        at = lambda x, y: {"type": "pointerMove", "x": int(r[0] + x * zoom), "y": int(r[1] + y * zoom), "duration": 50}
        acts = [at(x0, y0), {"type": "pointerDown", "button": 0}, at(x1, y1), {"type": "pointerUp", "button": 0}]
        http("POST", f"/session/{self.id}/actions", {"actions": [{"type": "pointer", "id": "m", "actions": acts}]})
    def shot(self, name):
        if SHOTS:
            png = http("GET", f"/session/{self.id}/screenshot")
            open(os.path.join(SHOTS, name), "wb").write(base64.b64decode(png))

def clipboard(target):
    for _ in range(50):
        p = subprocess.run(["xclip", "-selection", "clipboard", "-t", target, "-o"], capture_output=True, timeout=10)
        if p.returncode == 0 and p.stdout:
            return p.stdout
        time.sleep(0.1)
    raise AssertionError(f"clipboard has no {target}")

def saved(name):
    path = os.path.join(SAVE, name)
    for _ in range(100):
        if os.path.exists(path) and os.path.getsize(path):
            return path
        time.sleep(0.1)
    raise AssertionError(f"{name} was not written; folder has {os.listdir(SAVE)}")

def scenario(fn):
    try:
        fn()
        results.append(True)
        print("PASS ", fn.__name__, flush=True)
    except Exception as e:
        results.append(False)
        print("FAIL ", fn.__name__, repr(e)[:600], flush=True)

def view_search_copy_export():
    with App("multicolumn.pdf") as a:
        a.ready()
        a.wait("return document.querySelectorAll('.thumb').length === 2 && !!document.querySelector('.thumb img').src")
        a.wait("return document.getElementById('pageimg').naturalWidth > 500")
        a.wait("return document.querySelectorAll('#textlayer span').length > 100")
        text = a.wait("return document.querySelector('#panel pre')?.textContent")
        assert text.index("Alpha20") < text.index("Omega01"), "reading order"
        a.shot("text.png")
        a.button("Copy all")
        assert b"Alpha01" in clipboard("UTF8_STRING")
        a.js("const s = document.getElementById('search'); s.value = 'quetzal'; s.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter'}))")
        a.wait("return document.getElementById('panel').innerText.includes('1 matches')")
        a.js("document.querySelector('#panel .item').click()")
        a.wait("return document.getElementById('pageno').value === '2'")
        a.key("")  # PageUp
        a.wait("return document.getElementById('pageno').value === '1'")
        a.key("f", ctrl=True)
        a.wait("return document.activeElement.id === 'search'")
        a.js("document.activeElement.blur()")
        a.tab("Metadata")
        assert "Two Column Report" in a.panel()
        a.tab("Other")
        panel = a.panel()
        assert "Introduction" in panel and "https://example.com/report" in panel and "Reviewer" in panel, panel
        url = a.js("return location.href")
        a.js("[...document.querySelectorAll('#panel .item')].find(i => i.textContent.includes('example.com/report')).querySelector('button').click()")
        time.sleep(0.5)
        assert b"https://example.com/report" in clipboard("UTF8_STRING")
        assert a.js("return location.href") == url, "a link navigated"
        a.button("Export all", "#toolbar")
        with zipfile.ZipFile(saved("multicolumn.zip")) as z:
            assert json.loads(z.read("manifest.json"))["complete"] is True
        for fmt in ["txt", "md", "json", "xlsx"]:
            a.js("document.getElementById('format').value = arguments[0]", fmt)
            a.button("Export all", "#toolbar")
            saved(f"multicolumn.{fmt}")

def images_copy_and_save():
    with App("images.pdf") as a:
        a.ready()
        a.tab("Images")
        assert a.js("return document.querySelectorAll('#panel .item').length") == 7
        # Previews load lazily, so bring each one into view.
        for n in range(7):
            a.js("document.querySelectorAll('.preview')[arguments[0]].scrollIntoView()", n)
            a.wait(f"return document.querySelectorAll('.preview')[{n}].naturalWidth > 0", 15)
        a.shot("images.png")
        a.js("[...document.querySelectorAll('#panel .item')].find(i => i.textContent.includes('200×100')).querySelector('.head button').click()")
        png = clipboard("image/png")
        assert png[1:4] == b"PNG" and int.from_bytes(png[16:20], "big") == 200 and png[25] == 6, "not a 200px RGBA image"
        a.js("document.querySelectorAll('#panel input.pick')[0].click(); document.querySelectorAll('#panel input.pick')[1].click()")
        a.button("Copy selected", "#selbar")
        time.sleep(0.5)
        assert clipboard("text/html").count(b"data:image/png") == 2
        a.js("document.getElementById('format').value = 'png'")
        a.button("Export selected", "#toolbar")
        for _ in range(50):
            folder = os.path.join(SAVE, "folder")
            if os.path.isdir(folder) and len(os.listdir(folder)) == 2:
                break
            time.sleep(0.1)
        assert len(os.listdir(os.path.join(SAVE, "folder"))) == 2

def tables_edit_and_regions():
    with App("tables.pdf") as a:
        a.ready()
        a.tab("Tables")
        assert a.js("return document.querySelectorAll('#panel table').length") == 2
        a.js("const td = document.querySelector('#panel table tr:nth-child(3) td'); td.focus(); td.textContent = 'Edited cell'; td.blur()")
        a.shot("tables.png")
        time.sleep(0.5)
        a.js("document.querySelector('#panel .item .head button').click()")
        time.sleep(0.5)
        assert b"<td>Edited cell</td>" in clipboard("text/html")
        assert b"Edited cell\t12\t1.25" in clipboard("UTF8_STRING")
        a.button("Select area", "#toolbar")
        a.drag(100, 540, 320, 645)
        a.wait("return !document.getElementById('regionmenu').hidden")
        a.button("Copy PNG", "#regionmenu")
        time.sleep(1)
        png = clipboard("image/png")
        assert int.from_bytes(png[16:20], "big") > 800, "region is not high resolution"
        a.button("Save PNG…", "#regionmenu")
        saved("page-1-region.png")
        a.button("Close", "#regionmenu")
        a.drag(66, 250, 440, 330)
        a.button("Detect table", "#regionmenu")
        a.wait("return document.querySelectorAll('#panel table').length === 3")

def scanned_is_labelled():
    with App("scanned.pdf") as a:
        a.ready()
        assert "OCR output" in a.panel() and "quick brown fox" in a.panel()
        a.shot("ocr.png")

def password_prompt():
    with App("encrypted.pdf") as a:
        a.wait("return document.getElementById('password').open")
        a.js("document.getElementById('passwordinput').value = 'wrong'")
        a.button("Open", "#password")
        a.wait("return document.getElementById('password').open && document.getElementById('passwordmsg').textContent.includes('did not work')")
        a.js("document.getElementById('passwordinput').value = 'secret'")
        a.button("Open", "#password")
        a.ready()
        assert "Alpha01" in a.panel()

def restricted_file_blocks_copying():
    with App("restricted.pdf") as a:
        a.wait("return document.getElementById('panel').innerText.includes('does not permit')")
        a.wait("return document.getElementById('pageimg').naturalWidth > 0")
        assert a.js("return document.querySelectorAll('#textlayer span').length") == 0

def attachments_are_saved_not_opened():
    shutil.rmtree(os.path.join(SAVE, "folder"), ignore_errors=True)
    with App("attachments.pdf") as a:
        a.ready()
        a.tab("Attachments")
        assert "data.csv" in a.panel() and "evil_name.sh" in a.panel()
        a.button("Save")
        for _ in range(50):
            folder = os.path.join(SAVE, "folder")
            if os.path.isdir(folder) and os.listdir(folder):
                break
            time.sleep(0.1)
        # The first entry is the one the PDF calls "../../evil?name.sh".
        names = os.listdir(os.path.join(SAVE, "folder"))
        assert names == ["evil_name.sh"], names
        assert not os.access(os.path.join(SAVE, "folder", names[0]), os.X_OK)

def forms_are_listed():
    with App("forms.pdf") as a:
        a.ready()
        a.tab("Other")
        assert "Ada Lovelace" in a.panel()

def damage_is_reported():
    with App("broken-page.pdf") as a:
        a.ready()
        a.wait("return !document.getElementById('problems').hidden")
        a.js("document.getElementById('problems').click()")
        assert "Page 2" in a.panel()
        a.shot("problems.png")

def large_file_stays_responsive():
    with App("large.pdf") as a:
        a.wait("return !document.getElementById('progress').hidden && document.getElementById('bar').value > 0")
        a.js("const p = document.getElementById('pageno'); p.value = '900'; p.onchange({target: p})")
        a.wait("return document.getElementById('textlayer').textContent.includes('900')", 10)
        a.button("Cancel", "#progress")
        a.wait("return document.getElementById('progress').hidden", 10)
        loaded = a.js("return [...document.querySelectorAll('.thumb img')].filter(i => i.src).length")
        assert loaded < 60, f"thumbnails are not lazy: {loaded}"

def remote_content_is_blocked():
    with App("multicolumn.pdf") as a:
        a.ready()
        a.js("""window.__v = []; document.addEventListener('securitypolicyviolation', e => __v.push(e.effectiveDirective));
                fetch('https://example.com/').catch(() => __v.push('fetch-failed'));
                const i = new Image(); i.src = 'https://example.com/x.png'; document.body.append(i);
                const s = document.createElement('script'); s.textContent = 'window.__ran = 1'; document.body.append(s);""")
        time.sleep(1)
        seen = a.js("return __v")
        assert "connect-src" in seen and "img-src" in seen and a.js("return window.__ran || 0") == 0, seen

for s in [view_search_copy_export, images_copy_and_save, tables_edit_and_regions, scanned_is_labelled,
          password_prompt, restricted_file_blocks_copying, attachments_are_saved_not_opened,
          forms_are_listed, damage_is_reported, large_file_stays_responsive, remote_content_is_blocked]:
    os.environ.get("PDFX_ONLY") in (None, s.__name__) and scenario(s)
print(f"{sum(results)} passed, {len(results) - sum(results)} failed")
sys.exit(0 if results and all(results) else 1)
