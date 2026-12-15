"""Local desktop browser only. Exercise real touch targets under Android-style cutouts."""
from ui_drawer import APP, MOBILE_UA, FIXTURE, measure, check_android
from playwright.sync_api import sync_playwright
from urllib.request import urlopen
import re, os, subprocess, tempfile, time

BASE = "http://127.0.0.1:1458/"
CASES = [
    (320,568,0,0,0,0), (320,568,28,0,0,23),
    (360,800,31,0,20,32), (390,844,44,0,0,34),
    (640,320,0,34,0,20), (844,390,12,0,48,20),
    (915,412,8,54,0,28),
]

CHECK = """(sheet) => {
    const rect=(el) => el.getBoundingClientRect();
    const head=sheet.querySelector(".sheet-head"), profile=head.querySelector(".sheet-profile");
    const bar=sheet.querySelector(".sheet-scroll"), actions=[...head.querySelectorAll("button")];
    const visible=[...bar.querySelectorAll(".nav")].filter(b=>b.getClientRects().length>0);
    let bad=[], reachable=0;
    for(const el of visible) {
        el.scrollIntoView({block:"center",behavior:"instant"});
        const b=rect(el), v=rect(bar), mid=document.elementFromPoint((b.left+b.right)/2,(b.top+b.bottom)/2);
        if (b.left < v.left-1 || b.right > v.right+1 || b.top < v.top-1 || b.bottom > v.bottom+1
             || el.scrollWidth>el.clientWidth+1 || b.height<48 || !el.contains(mid)) bad.push(el.innerText.slice(0,20));
        else reachable++;
    }
    const [p,close,accounts]=actions.map(rect);
    return {bad,reachable,headTop:rect(head).top,profileLeft:rect(profile).left,
       noOverlap:p.right <= accounts.left && accounts.right <= close.left,
       touch:actions.every(b=>rect(b).width>=48 && rect(b).height>=48),
       bottom:rect(bar).bottom,right:rect(sheet).right,sw:bar.scrollWidth,cw:bar.clientWidth,
       elides:getComputedStyle(profile.querySelector("b")).textOverflow==="ellipsis",
       loaded:document.fonts.check("500 15px Inter")};
}"""

def run(browser):
    ctx=browser.new_context(viewport={"width":320,"height":568},is_mobile=True,has_touch=True,
                            user_agent=MOBILE_UA,color_scheme="dark",device_scale_factor=1,reduced_motion="reduce")
    p=ctx.new_page()
    errors=[]
    p.on("pageerror",lambda e:errors.append(str(e)))
    p.on("response",lambda r:errors.append("HTTP "+str(r.status)) if r.status>=400 else None)
    p.add_init_script("localStorage.setItem('notify_setup','1');localStorage.setItem('update_auto','0');localStorage.setItem('motion','off');")
    def route(r):
        if not r.request.url.startswith(BASE):
            r.abort()
        elif "/src/dev-mock.ts" in r.request.url:
            res=r.fetch()
            r.fulfill(response=res,body=res.text()+"\n"+FIXTURE)
        else:r.continue_()
    p.route(re.compile(".*"),route)
    p.goto(BASE)
    p.locator(".chat-index").wait_for()
    cdp=ctx.new_cdp_session(p)
    sheet=p.get_by_role("dialog",name="Главное меню")
    for w,h,top,left,right,bottom in CASES:
        p.set_viewport_size({"width":w,"height":h})
        insets=dict(top=top,left=left,right=right,bottom=bottom)
        cdp.send("Emulation.setSafeAreaInsetsOverride",{"insets":insets})
        trigger=p.locator(".menu-toggle:visible").first
        for action in ["close","outside","back"]:
            trigger.tap()
            sheet.wait_for()
            p.evaluate("document.fonts.ready")
            assert p.locator(".panel").evaluate("e=>e.inert")
            box=measure(p)
            check_android(box, f"{w}x{h} {action}")
            target=min(308,w-max(42,right+24))
            assert abs(box["width"]-target)<=1, (box,target)
            assert p.evaluate("document.activeElement.classList.contains('sheet-close')")
            if action=="close":
                sheet.get_by_role("button",name="Аккаунты",exact=True).tap()
                p.locator(".sheet-accounts .account-option").first.wait_for()
                m=sheet.evaluate(CHECK)
                assert not m["bad"] and m["reachable"]>=22 and m["noOverlap"] and m["touch"] and m["elides"],m
                assert m["headTop"]>=top-1 and m["profileLeft"]>=left and m["bottom"]<=h-bottom+1,m
                assert m["sw"]<=m["cw"]+1 and m["right"]<=w-right-24+1,m
                assert abs(m["headTop"]-box["headerTop"])<=1 and m["loaded"],m
                sheet.get_by_role("button",name="Закрыть меню").tap()
            elif action=="outside":
                p.touchscreen.tap(w-right-12,max(top+36,h//2))
            else:p.go_back()
            sheet.wait_for(state="detached")
            assert not p.locator(".panel").evaluate("e=>e.inert")
            assert trigger.evaluate("e=>e===document.activeElement"),(w,action)
            assert not errors,errors
        print("PASS",w,h,insets,"width",box["width"],"rows",m["reachable"],"close/outside/back/focus",flush=True)
    ctx.close()

if __name__=="__main__":
    with tempfile.TemporaryFile() as log:
        vite=subprocess.Popen(["node","node_modules/vite/bin/vite.js","--host","127.0.0.1","--port","1458","--strictPort"],cwd=APP,stdout=log,stderr=log)
        try:
            for _ in range(150):
                try:
                    with urlopen(BASE,timeout=1):break
                except OSError:time.sleep(.1)
            else:raise RuntimeError("Vite failed to start")
            with sync_playwright() as pw:
                b=pw.chromium.launch(executable_path=os.environ.get("MYCEL_CHROMIUM"),headless=True,
                    args=["--disable-dev-shm-usage","--disable-background-networking","--no-first-run"])
                run(b)
                b.close()
        finally:
            vite.terminate()
            vite.wait(timeout=10)
