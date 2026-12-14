"""Browser smoke through the real Solid entry point, with Vite's local mock.

After npm ci and installing Python Playwright + Chromium, run
python tests/ui_smoke.py from apps/mycel-app. No real accounts or HTTP traffic
outside the loopback Vite server. Never substitute an installed Tauri app.
"""

import os
import subprocess
import time
from pathlib import Path
from urllib.error import URLError
from urllib.request import urlopen

from playwright.sync_api import sync_playwright

APP = Path(__file__).resolve().parent.parent
BASE = "http://127.0.0.1:1454/"
BRIDGE = r"""
;(() => {
  const ipc = window.__TAURI_INTERNALS__, invoke = ipc.invoke;
  const state = window.testState = {active: false, calls: 0, concurrent: 0, links: []};
  ipc.invoke = async (command, args, options) => {
    if (command === "status") {
      const status = await invoke(command, args, options);
      return {...status, generation: 0, current: state.active ? "s1" : null, in_space: state.active};
    }
    if (command === "unlock") {
      state.calls++;
      state.concurrent++;
      state.max = Math.max(state.concurrent, state.max || 0);
      await new Promise(resolve => setTimeout(resolve, 60));
      state.concurrent--;
      if (state.calls === 1) throw "database error: Database already open. Cannot acquire lock.: Database already open. Cannot acquire lock.";
      if (window.scenario === "offline" && !state.online) throw "network unreachable";
      if (window.scenario === "missing") throw "no saved password";
      state.active = true;
      return true;
    }
    if (command === "open_link") { state.links.push(args.url); return; }
    if (command === "history" && args.chat === "b2c4") {
      const rows = await invoke(command, args, options);
      const line = (id, text) => ({...rows.at(-1), id, text});
      return [...rows, line("one", "Поездка"), line("two", "javascript:alert(1) file:///x"),
        line("last", "Ссылка: https://example.org/trip?q=1.")];
    }
    return invoke(command, args, options);
  };
})();
"""


def route(request):
    if not request.request.url.startswith(BASE):
        request.abort()
    elif "/src/dev-mock.ts" in request.request.url:
        original = request.fetch()
        request.fulfill(response=original, body=original.text() + "\n" + BRIDGE)
    else:
        request.continue_()


def check(browser, mobile, scenario):
    ctx = browser.new_context(
        viewport={"width": 390 if mobile else 1280, "height": 844},
        is_mobile=mobile,
        has_touch=mobile,
        user_agent="Android 15 Mobile" if mobile else "Desktop",
        reduced_motion="reduce",
    )
    page = ctx.new_page()
    page.set_default_timeout(15000)
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.route("**/*", route)
    page.add_init_script(f"window.scenario='{scenario}'; localStorage.setItem('motion','off'); localStorage.setItem('notify_setup','1');")
    page.goto(BASE, wait_until="domcontentloaded")
    if scenario == "missing":
        page.locator("#space-password").wait_for()
        assert not page.evaluate("testState.active")
    else:
        if scenario == "offline":
            page.get_by_text("Нет соединения.", exact=False).first.wait_for()
            assert not page.locator("#space-password").count()
            page.evaluate("""() => {
              testState.online = true;
              for (let i=0;i<8;i++) {
                dispatchEvent(new Event('online'));
                dispatchEvent(new Event('pageshow'));
                document.dispatchEvent(new Event('visibilitychange'));
              }
            }""")
        page.locator(".chat-row").filter(has_text="Анна").first.click()
        url = page.locator(".msg[data-id=last] .ext")
        url.wait_for()
        assert page.evaluate("testState.max === 1 && testState.active")
        assert page.locator(".msg[data-id=two] a").count() == 0
        if mobile:
            url.tap()
            bounds = url.bounding_box()
            touch = ctx.new_cdp_session(page)
            point = {"x": bounds["x"] + 8, "y": bounds["y"] + 6, "id": 1}
            touch.send("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": [point]})
            page.locator(".message-menu").wait_for()
            touch.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        else:
            url.click()
            page.locator(".msg[data-id=last]").focus()
            page.keyboard.press("Shift+F10")
        page.locator(".message-menu > button").filter(has_text="Выделить").click()
        page.locator(".msg[data-id=one]").click()
        assert page.locator(".msg.sel").count() == 2
        assert page.evaluate("testState.links") == ["https://example.org/trip?q=1"]
        assert page.url == BASE
        if mobile:
            page.go_back()
        else:
            page.keyboard.press("Escape")
        page.locator(".selbar").wait_for(state="detached")
        assert page.locator(".chat .composer").is_visible()
    assert not errors, errors
    ctx.close()
    print("PASS", "touch" if mobile else "desktop", scenario, flush=True)


if __name__ == "__main__":
    server = subprocess.Popen(
        ["node", "node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", "1454", "--strictPort"],
        cwd=APP,
    )
    try:
        for _ in range(150):
            if server.poll() is not None:
                raise RuntimeError("Vite did not start; check port 1454")
            try:
                with urlopen(BASE, timeout=1):
                    break
            except URLError:
                time.sleep(0.1)
        else:
            raise TimeoutError("Vite did not start")
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=os.getenv("MYCEL_CHROMIUM"), headless=True)
            check(browser, False, "busy")
            check(browser, True, "offline")
            check(browser, True, "missing")
            browser.close()
    finally:
        server.terminate()
        try:
            server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            server.kill()
