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
  const state = window.testState = {active: false, calls: 0, concurrent: 0, links: [], keyboard: [], shown: false};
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
    if (command === "plugin:event|listen" && args.event === "composer-ime") {
      state.insets = (shown) => {
        state.shown = shown;
        ipc.runCallback(args.handler, {event: args.event, payload: shown, id: args.handler});
      };
      return args.handler;
    }
    if (command === "composer_ime") {
      if (args.show === null) return state.shown;
      state.keyboard.push(args.show);
      return true; // Dispatch alone must not toggle the button.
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


def menu(page, mobile):
    entry = page.locator(".menu-toggle:visible").first
    sheet = page.get_by_role("dialog", name="Главное меню")
    entry.click()
    sheet.wait_for()
    box = sheet.bounding_box()
    assert box is not None
    if mobile:
        # Android 0.5.7 reserves an outside tap area and caps the profile row.
        assert abs(box["width"] - min(308, page.viewport_size["width"] - 42)) <= 1
        assert page.viewport_size["width"] - box["x"] - box["width"] >= 41
        assert sheet.locator(".sheet-head").bounding_box()["height"] <= 76
        assert sheet.locator(".sheet-close").bounding_box()["width"] >= 48
    else:
        assert 270 <= box["width"] <= 292
    assert sheet.locator(".nav").first.bounding_box()["height"] == (48 if mobile else 39)
    assert sheet.locator(".sheet-profile .avatar").is_visible()
    assert sheet.locator(".sheet-profile b").inner_text()
    assert sheet.locator(".net").is_visible()
    dark = sheet.get_by_role("switch", name="Ночная тема")
    initial = page.evaluate("document.documentElement.dataset.theme")
    checked = dark.get_attribute("aria-checked")
    dark.click()
    assert dark.get_attribute("aria-checked") != checked
    dark.click()
    assert page.evaluate("document.documentElement.dataset.theme") == initial
    page.keyboard.press("End")
    assert dark.evaluate("b => b === document.activeElement")
    page.keyboard.press("Tab")
    assert sheet.locator(".sheet-profile").evaluate("b => b === document.activeElement")
    if mobile:
        page.go_back()
    else:
        page.keyboard.press("Escape")
    sheet.wait_for(state="detached")
    assert entry.evaluate("b => b === document.activeElement")
    entry.click()
    sheet.get_by_role("button", name="Закрыть меню").click()
    sheet.wait_for(state="detached")
    entry.click()
    sheet.wait_for()
    page.mouse.click(page.viewport_size["width"] - 5, 80)
    sheet.wait_for(state="detached")


def keyboard(page, mobile):
    # This verifies the DOM/IPC contract. Actual IME visibility needs an Android device.
    button = page.locator(".ime-toggle")
    if not mobile:
        assert not button.count()
        assert page.evaluate("!testState.insets")
        return
    edit = page.locator(".composer textarea")
    assert button.get_attribute("aria-label") == "Показать клавиатуру"
    assert page.evaluate("testState.keyboard") == []
    edit.fill("Черновик сообщения")
    edit.evaluate("el => el.setSelectionRange(2,6,'backward')")
    button.tap()
    assert page.evaluate("testState.keyboard") == [True]
    assert button.get_attribute("aria-pressed") == "false"
    page.evaluate("testState.insets(true)")
    assert button.get_attribute("aria-label") == "Скрыть клавиатуру"
    button.tap()
    assert page.evaluate("testState.keyboard") == [True, False]
    assert button.get_attribute("aria-pressed") == "true"
    page.evaluate("testState.insets(false)")
    assert edit.get_attribute("inputmode") == "none"
    assert edit.evaluate("e => document.activeElement===e && !e.disabled && !e.readOnly")
    edit.evaluate("el => el.blur()")
    button.tap()
    assert page.evaluate("testState.keyboard") == [True, False, True]
    assert edit.get_attribute("inputmode") is None
    assert edit.evaluate("el => [el.selectionStart,el.selectionEnd,el.selectionDirection,document.activeElement === el]") == [2, 6, "backward", True]
    page.evaluate("testState.insets(true); testState.insets(false)")  # system Back
    assert button.get_attribute("aria-pressed") == "false"
    assert edit.input_value() == "Черновик сообщения"
    assert edit.is_visible()
    page.evaluate("testState.insets(true)")
    button.tap()
    page.evaluate("testState.insets(false)")
    edit.tap()
    assert edit.get_attribute("inputmode") is None
    assert page.evaluate("testState.keyboard") == [True, False, True, False, True]
    assert edit.input_value() == "Черновик сообщения"
    assert page.locator(".msg").filter(has_text="Черновик сообщения").count() == 0
    page.set_viewport_size({"width": 320, "height": 568})
    button_box = button.bounding_box()
    attach = page.locator(".composer .attach-trigger").bounding_box()
    assert button_box["width"] >= 44 and button_box["height"] >= 44
    assert button_box["x"] + button_box["width"] <= attach["x"]
    assert edit.bounding_box()["width"] >= 95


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
        page.locator(".chat-row").first.wait_for()
        menu(page, mobile)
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
        keyboard(page, mobile)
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
