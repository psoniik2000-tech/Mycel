"""Exercise actual drawer markup with locally generated accounts; no real users or network."""
import os
import re
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.request import urlopen

from playwright.sync_api import sync_playwright

from ui_settings import BRIDGE

APP = Path(__file__).resolve().parent.parent
PORT = "1457"
BASE = f"http://127.0.0.1:{PORT}/"
MOBILE_UA = "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 Chrome/145.0.0.0 Mobile Safari/537.36"
DESKTOP_UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/145.0.0.0 Safari/537.36"
FIXTURE = BRIDGE.replace(
    " const people=",
    """ rows.push(...Array.from({length:15},(_,i)=>({id:'qa'+i,name:'Личные чаты',remembered:false})));
        const people=""",
).replace('name:"Тест Альфа",me:true', 'name:"Длинное тестовое имя владельца Android",me:true')
assert FIXTURE != BRIDGE


def measure(page):
    return page.locator(".navigation-sheet").evaluate("""el=>{
      const b=el.getBoundingClientRect(), head=el.querySelector(".sheet-head").getBoundingClientRect();
      const b2=el.querySelector(".sheet-close, [aria-label='Закрыть меню']").getBoundingClientRect();
      const profile=el.querySelector(".sheet-profile").getBoundingClientRect();
      const scroll=el.querySelector(".sheet-scroll");
      return {left:b.left,right:b.right,width:b.width,height:b.height,
        header:head.height,headerTop:head.top,closeWidth:b2.width,closeHeight:b2.height,closeX:b2.x,
        rightProfile:profile.right,scrollable:scroll?.scrollHeight>scroll?.clientHeight,
        vw:window.innerWidth,vh:window.innerHeight};
    }""")


def check_android(measured, label):
    m = measured
    assert abs(m["left"]) <= 1, (label, m)
    assert 220 <= m["width"] <= 308.5 and m["right"] <= m["vw"] - 40, (label,m)
    assert 48 <= m["header"] <= 76 and m["closeWidth"] >= 48 and m["closeHeight"] >= 48, (label,m)
    assert m["rightProfile"] < m["closeX"] and m["height"] <= m["vh"] + 1, (label,m)


def browser_case(browser, viewport, mobile, capture=None, check=True):
    c = browser.new_context(viewport=viewport, user_agent=MOBILE_UA if mobile else DESKTOP_UA,
                            is_mobile=mobile, has_touch=mobile, device_scale_factor=1,
                            color_scheme="dark" if mobile else "light")
    p = c.new_page()
    errors = []
    p.on("pageerror", lambda e: errors.append(str(e)))
    p.add_init_script("localStorage.setItem('notify_setup','1');localStorage.setItem('update_auto','0');")
    def route(r):
        if not r.request.url.startswith(BASE):
            r.abort()
        elif "/src/dev-mock.ts" in r.request.url:
            response = r.fetch()
            r.fulfill(response=response, body=response.text()+"\n"+FIXTURE)
        else:
            r.continue_()
    p.route(re.compile(".*"), route)
    p.goto(BASE)
    p.locator(".chat-index").wait_for()
    trigger = p.locator(".menu-toggle:visible").first
    trigger.click()
    drawer = p.get_by_role("dialog",name="Главное меню")
    drawer.wait_for()
    before = measure(p)
    if capture:
        p.screenshot(path=str(capture),animations="disabled")
    if not check:
        c.close()
        return before
    assert p.locator(".panel").evaluate("e=>e.inert")
    assert not errors, errors
    if mobile:
        assert drawer.get_attribute("class").find("navigation-sheet--android") >= 0
        check_android(before, "initial Android")
        assert p.evaluate("document.activeElement?.getAttribute('aria-label')==='Закрыть меню'")
        drawer.get_by_role("button",name="Аккаунты",exact=True).click()
        assert drawer.locator(".account-option").count() >= 16
        long = measure(p)
        assert long["scrollable"], long
        drawer.locator(".sheet-scroll").evaluate("e=>e.scrollTop=e.scrollHeight")
        assert abs(measure(p)["headerTop"]-before["headerTop"]) <= 1
        p.keyboard.press("Home")
        assert drawer.evaluate("e=>e.contains(document.activeElement)")
        p.set_viewport_size({"width":915,"height":412})
        landscape = measure(p)
        check_android(landscape,"rotate with drawer open")
        assert drawer.get_by_role("button",name="Аккаунты",exact=True).get_attribute("aria-expanded")=="true"
        p.go_back()
        drawer.wait_for(state="detached")
        assert not p.locator(".panel").evaluate("e=>e.inert")
        print("PASS Android drawer",viewport,"rotation/footer-scroll/Back/focus",before,"->",landscape,flush=True)
    else:
        assert drawer.locator(".sheet-scroll").count() == 0
        assert viewport["width"]==1280 and abs(before["width"]-270)<=1 and before["header"]>=90, before
        p.keyboard.press("Escape")
        drawer.wait_for(state="detached")
        assert trigger.evaluate("e=>e===document.activeElement")
        print("PASS Windows-size desktop drawer unchanged; Escape restored focus",before,flush=True)
    assert not errors, errors
    c.close()
    return before


def cases(browser, source, root=None, before=False):
    with tempfile.TemporaryFile() as log:
        process = subprocess.Popen(["node","node_modules/vite/bin/vite.js","--host","127.0.0.1","--port",PORT,"--strictPort"],
                                   cwd=source,stdout=log,stderr=log)
        try:
            for _ in range(100):
                try:
                    with urlopen(BASE,timeout=1): break
                except OSError: time.sleep(.1)
            else:
                log.seek(0)
                raise RuntimeError(log.read().decode(errors="replace"))
            layouts=[(320,568,True),(390,844,True),(844,390,True),(1280,820,False)]
            for w,h,m in layouts:
                shot=root/f'{"before" if before else "after"}-{w}x{h}.png' if root else None
                if before and (w,h)!=(390,844): continue
                result=browser_case(browser,{"width":w,"height":h},m,capture=shot,check=not before)
                if before: print("BASELINE Android 0.5.6",result,flush=True)
        finally:
            process.terminate()
            process.wait(timeout=5)


if __name__=="__main__":
    root=Path(os.environ["MYCEL_QA_DRAWER_SHOTS"]).resolve() if "MYCEL_QA_DRAWER_SHOTS" in os.environ else None
    if root: root.mkdir(parents=True,exist_ok=True)
    with sync_playwright() as play:
        b=play.chromium.launch(executable_path=os.environ.get("MYCEL_QA_CHROMIUM"),headless=True,
                               args=["--disable-dev-shm-usage","--disable-background-networking","--no-first-run"])
        if "MYCEL_QA_BEFORE" in os.environ:
            cases(b,Path(os.environ["MYCEL_QA_BEFORE"]),root,before=True)
        cases(b,APP,root)
        b.close()
