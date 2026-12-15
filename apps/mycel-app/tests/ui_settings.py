"""Solid UI smoke on Chromium, with synthetic native responses and loopback only."""
import base64
import io
import json
import os
import re
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.request import urlopen

from PIL import Image
from playwright.sync_api import sync_playwright

APP = Path(__file__).resolve().parent.parent
BASE = "http://127.0.0.1:1456/"
BRIDGE = r"""
;(() => {
 const ipc=window.__TAURI_INTERNALS__, call=ipc.invoke;
 const rev="3518".repeat(16);
 const photo=()=>Uint8Array.from(atob(window.photoWebp),c=>c.charCodeAt(0)).buffer;
 const rows=[{id:"a",name:"Личные чаты",remembered:true},{id:"b",name:"Личные чаты",remembered:false},
             {id:"ga",name:"Группа Альфы",remembered:true,profileOwner:"a"},
             {id:"gb",name:"Группа Беты",remembered:true,profileOwner:"b"},
             {id:"legacy",name:"Прежняя группа",remembered:true}];
 const people={a:[{id:"11111111",name:"Тест Альфа",me:true,admin:true,avatar:"A",color:0},{id:"b2c4",name:"Контакт Альфы"}],
               b:[{id:"22222222",name:"Тест Бета",me:true,admin:true,avatar:"B",color:1},{id:"b2c4",name:"Контакт Беты"}]};
 const q=window.qa={space:localStorage.getItem("fixture-current")||"a",writes:[],concurrent:0,max:0,
   readsHeld:[],subs:new Map(),profiles:{},calls:[],closed:false};
 q.emit=(event,payload)=>{for (const e of q.subs.values()) if(e.event===event) ipc.runCallback(e.handler,{event,payload,id:e.handler})};
 ipc.invoke=async(cmd,a,o)=>{
   if(cmd==="plugin:event|listen"){q.subs.set(a.handler,a);return a.handler;}
   if(cmd==="plugin:event|unlisten"){q.subs.delete(a.eventId);return;}
   if(cmd==="status")return {spaces:rows,current:q.space,last:q.space,generation:0,dir:"/fixture",in_space:!!q.space};
   if(cmd==="unlock"){
      if(a.id==="b"&&a.password!=="fixture-beta")throw "wrong password or corrupt database";
      q.space=a.id;localStorage.setItem("fixture-current",a.id);return true;
   }
   if(cmd==="close_space"){q.closed=true;q.space=null;return;}
   if(cmd==="members"){
     const snapshot=structuredClone(people[q.space]);
     if(q.hold){q.hold=false;return new Promise(r=>q.readsHeld.push(()=>r(snapshot)));}
     return snapshot;
   }
   if(cmd==="get_look"){
     if(q.holdTheme){q.holdTheme=false;return new Promise(r=>q.readTheme=r);}
     return localStorage.getItem("server-look:"+a.space);
   }
   if(cmd==="set_look"){
      q.writes.push(a);q.max=Math.max(q.max,++q.concurrent);await new Promise(r=>setTimeout(r,60));q.concurrent--;
      if(q.space!==a.space)throw "session retired";
      localStorage.setItem("server-look:"+a.space,a.v);return;
   }
   if(cmd==="set_profile"){
     if(q.space!==a.space)throw "session retired";
     q.profiles[a.space]=a;
     if(a.photo)people[a.space][0].photoRevision=a.photo.action==="set"?rev:null;
     return;
   }
   if(cmd==="prepare_avatar"){
     if(o.headers.space!==q.space||new Uint8Array(a)[0]!==137)throw "Не удалось прочитать фото";
     return photo();
   }
   if(cmd==="profile_avatar")return a.space===q.space&&a.revision===rev?photo():null;
   if(cmd==="android_notification_settings"){
      q.calls.push(a.action);
      if(a.action==="soundStatus"){
        if(q.holdSound){q.holdSound=false;return new Promise(r=>q.readSound=r);}
        return q.soundStatus || "";
      }
      return a.action==="status"?"1,1,0":"";
   }
   if(cmd==="set_notification_sound"){q.calls.push(a.enabled);return;}
   if(cmd==="android_background_mode")return a.enabled??false;
   if(cmd==="composer_ime")return false;
   return call(cmd,a,o);
 };
})();
"""


def check(value, name):
    assert value, name
    print("PASS", name, flush=True)


def run(ctx, mobile, webp, png, shots):
    p=ctx.new_page()
    errors=[]
    p.on("pageerror", lambda e: errors.append(str(e)))
    p.add_init_script("window.photoWebp="+json.dumps(webp)+";localStorage.setItem('notify_setup','1');localStorage.setItem('update_auto','0');")
    def route(r):
        if not r.request.url.startswith(BASE): r.abort()
        elif "/src/dev-mock.ts" in r.request.url:
            res=r.fetch()
            r.fulfill(response=res,body=res.text()+"\n"+BRIDGE)
        else: r.continue_()
    p.route(re.compile(".*"),route)
    p.goto(BASE)
    trigger=p.locator(".menu-toggle:visible").first
    drawer=p.get_by_role("dialog",name="Главное меню")
    modal=p.locator(".settings-dialog")
    index=p.locator(".chat-index")
    key="android" if mobile else "desktop"
    def snap(name):
        if shots: p.screenshot(path=str(shots/(key+"-"+name+".png")),animations="disabled")
    def scan(selector, name):
        axe_path = os.environ.get("MYCEL_QA_AXE")
        if not axe_path:
            return
        if not p.evaluate("!!window.axe"):
            p.add_script_tag(path=axe_path)
        violations = p.evaluate("""async sel => {
          const {violations} = await axe.run(sel,{runOnly:{type:"tag",values:["wcag2a","wcag2aa","wcag21a","wcag21aa"]}});
          return violations.map(v=>[v.id,v.nodes.map(n=>[n.target,n.html,n.failureSummary])]);
        }""",selector)
        check(not violations,key+" Axe "+name+" "+repr(violations))
    def menu():
        trigger.click()
        drawer.wait_for()
    def settings():
        menu()
        drawer.get_by_role("button",name="Настройки",exact=True).click()
        modal.wait_for()
    def heading(name):
        p.wait_for_function("(s)=>document.querySelector('#settings-title')?.textContent===s",arg=name)
    def section(name):
        modal.get_by_role("button",name=re.compile("^"+name+" ")).first.click()
        heading(name)
    def back():
        modal.get_by_role("button",name="К разделам настроек").click()
        heading("Настройки")
    def close():
        modal.get_by_role("button",name="Закрыть настройки").click()
        modal.wait_for(state="detached")
    index.wait_for()
    settings()
    b=modal.bounding_box()
    check(abs(2*b["x"]+b["width"]-p.viewport_size["width"])<=2 and abs(2*b["y"]+b["height"]-p.viewport_size["height"])<=2,key+" centered settings")
    check(p.locator(".panel").evaluate("e=>e.inert") and modal.get_by_role("button",name="Закрыть настройки").count()==1,key+" one settings close and inert background")
    snap("settings")
    scan(".settings-dialog","settings")
    section("Уведомления")
    check(modal.get_by_label("Звук отправки сообщений").is_visible(),key+" separate notification settings")
    if mobile:
        modal.get_by_role("button",name="Звук уведомлений закрытого Mycel").click()
        p.wait_for_function("qa.calls.includes('wake')")
        check(p.evaluate("qa.calls.includes('soundStatus')"),key+" queries the sound-status bridge")
        warning = "Плашки Mycel без звука."
        p.evaluate("s=>{qa.soundStatus=s;dispatchEvent(new Event('focus'))}", warning)
        modal.get_by_text(warning, exact=True).wait_for()
        modal.get_by_role("button", name="Звук и баннеры в настройках Android").click()
        p.wait_for_function("qa.calls.includes('system')")
        p.evaluate("qa.holdSound=true;dispatchEvent(new Event('focus'))")
        p.wait_for_function("!!qa.readSound")
        p.evaluate("qa.soundStatus='';document.dispatchEvent(new Event('visibilitychange'))")
        modal.get_by_text(warning, exact=True).wait_for(state="detached")
        p.evaluate("s=>{qa.readSound(s)}", warning)
        p.evaluate("()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))")
        check(not modal.get_by_text(warning, exact=True).count(),key+" late overlay mute warning ignored after returning")
        modal.get_by_role("button",name="Проверить системное уведомление").click()
        p.wait_for_function("qa.calls.includes('test')")
        p.go_back()
        heading("Настройки")
        section("Уведомления")
    else:
        modal.get_by_label("Звук входящих сообщений").uncheck()
        p.wait_for_function("qa.calls.includes(false)")
    snap("notifications")
    scan(".settings-dialog","notifications")
    back()
    section("Оформление")
    check(modal.locator(".settings-detail").evaluate("e=>getComputedStyle(e).transform==='none'"),key+" no horizontal slide")
    p.evaluate("qa.holdTheme=true;dispatchEvent(new Event('focus'))")
    p.wait_for_function("!!qa.readTheme")
    modal.get_by_role("button",name="Тёмная",exact=True).click()
    p.evaluate("qa.readTheme('light green')")
    check(p.locator("html").get_attribute("data-theme")=="dark",key+" stale focus response ignored")
    modal.get_by_role("button",name="Как в системе").click()
    close()
    check(index.is_visible() and not p.evaluate("qa.closed"),key+" close leaves app running")
    menu()
    dark=drawer.get_by_role("switch",name="Ночная тема")
    dark.evaluate("e=>{for(let i=0;i<151;i++)e.click()}")
    p.wait_for_function("qa.writes.at(-1)?.v==='dark blue'&&!qa.concurrent")
    check(p.evaluate("qa.writes.length<=3&&qa.max===1&&qa.writes.every(v=>v.space==='a')"),key+" 151 toggles, one writer, no cross-account writes")
    dark.evaluate("e=>e.click()")
    p.reload()
    trigger.wait_for()
    p.wait_for_function("document.documentElement.dataset.theme==='system'")
    check(p.evaluate("localStorage.getItem('look:a')?.endsWith('system blue')"),key+" last theme survives immediate reload")
    menu()
    drawer.get_by_role("button",name="Аккаунты",exact=True).click()
    snap("drawer")
    scan(".navigation-sheet","account menu")
    check(drawer.get_by_role("group",name="Аккаунты на этом устройстве").get_by_text("Тест Альфа").is_visible(),key+" account list in drawer")
    check(all(drawer.locator(".nav svg").evaluate_all("xs=>xs.map(x=>Math.abs(x.getBoundingClientRect().width-22)<1&&getComputedStyle(x).overflow==='visible')")),key+" icons a fixed non-clipping frame")
    drawer.get_by_role("button",name="Закрыть меню").click()
    drawer.wait_for(state="detached")
    check(index.get_by_text("Группа Альфы").is_visible() and not index.get_by_text("Группа Беты").count() and not index.get_by_text("Прежняя группа").count(),key+" profile-owned group scope")
    index.get_by_text("Контакт Альфы",exact=True).click()
    draft=p.locator(".composer textarea")
    draft.fill("Черновик Альфы")
    if mobile: p.go_back()
    settings()
    modal.get_by_role("button",name=re.compile("^Тест Альфа")).click()
    heading("Профиль")
    inp=modal.locator("input[type=file]")
    inp.set_input_files({"name":"fake.png","mimeType":"image/png","buffer":b"not a picture"})
    modal.get_by_role("alert").wait_for()
    inp.set_input_files({"name":"portrait.png","mimeType":"image/png","buffer":png})
    modal.get_by_alt_text("Фото профиля").wait_for()
    modal.get_by_role("button",name="Сохранить профиль",exact=True).click()
    p.wait_for_function("qa.profiles.a?.photo?.action==='set'")
    snap("profile")
    scan(".settings-dialog","profile photo")
    modal.get_by_role("button",name="Убрать фото").click()
    modal.get_by_role("button",name="Сохранить профиль",exact=True).click()
    p.wait_for_function("qa.profiles.a?.photo?.action==='remove'")
    close()
    p.evaluate("qa.hold=true;qa.emit('changed',['a','b2c4'])")
    p.wait_for_function("qa.readsHeld.length===1")
    menu()
    drawer.get_by_role("button",name="Аккаунты",exact=True).click()
    drawer.get_by_role("button",name="Аккаунт 2",exact=True).click()
    access=p.locator(".access-card")
    access.get_by_label("Пароль",exact=True).fill("wrong")
    access.get_by_role("button",name="Открыть",exact=True).click()
    access.get_by_role("alert").wait_for()
    access.get_by_label("Пароль",exact=True).fill("fixture-beta")
    access.get_by_role("button",name="Открыть",exact=True).click()
    index.get_by_text("Контакт Беты",exact=True).wait_for()
    p.evaluate("""qa.readsHeld.pop()();qa.emit("typing",{space:"a",chat:"b2c4",author:"b2c4",voice:false,done:false});
       qa.emit("message-alert",{space:"a",chat:"b2c4",message:"old",title:"Чужая сессия",body:"Старый текст"})""")
    check(not index.get_by_text("Контакт Альфы").count() and not p.get_by_text("Чужая сессия").count(),key+" rejects stale members and notifications")
    check(index.get_by_text("Группа Беты").is_visible() and not index.get_by_text("Группа Альфы").count(),key+" other groups stay separate")
    index.get_by_text("Контакт Беты",exact=True).click()
    check(draft.input_value()=="" and not p.get_by_text("печатает…").count(),key+" same chat id, separate drafts and typing")
    if mobile: p.go_back()
    menu()
    drawer.get_by_role("button",name="Аккаунты",exact=True).click()
    drawer.get_by_role("button",name="Тест Альфа",exact=True).click()
    index.get_by_text("Контакт Альфы",exact=True).click()
    check(draft.input_value()=="Черновик Альфы",key+" original draft recovered")
    check(not errors,key+" no browser runtime errors: "+repr(errors))
    p.close()


def main():
    img=Image.new("RGB",(160,160),(71,110,139))
    b=io.BytesIO()
    img.save(b,"WEBP")
    webp=base64.b64encode(b.getvalue()).decode()
    b=io.BytesIO()
    img.save(b,"PNG")
    shots=Path(os.environ["MYCEL_QA_SETTINGS_SHOTS"]) if "MYCEL_QA_SETTINGS_SHOTS" in os.environ else None
    if shots: shots.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryFile() as log:
        proc=subprocess.Popen(["node","node_modules/vite/bin/vite.js","--host","127.0.0.1","--port","1456","--strictPort"],cwd=APP,stdout=log,stderr=log)
        try:
            for _ in range(80):
                try:
                    with urlopen(BASE,timeout=1): break
                except OSError: time.sleep(.1)
            else:
                log.seek(0)
                raise RuntimeError(log.read().decode(errors="replace"))
            with sync_playwright() as play:
                browser=play.chromium.launch(executable_path=os.environ.get("MYCEL_QA_CHROMIUM"),headless=True,args=["--disable-dev-shm-usage","--disable-background-networking","--no-first-run"])
                for size,ua,mobile in [
                    ((1280,840),"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/140.0.0.0 Safari/537.36",False),
                    ((390,844),"Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 Chrome/140.0.0.0 Mobile Safari/537.36",True),
                ]:
                    ctx=browser.new_context(viewport=dict(zip(("width","height"),size)),user_agent=ua,is_mobile=mobile,has_touch=mobile,color_scheme="light",device_scale_factor=1)
                    run(ctx,mobile,webp,b.getvalue(),shots)
                    ctx.close()
                browser.close()
        finally:
            proc.terminate()
            proc.wait(timeout=5)


if __name__=="__main__":
    main()
