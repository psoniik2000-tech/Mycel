// Synthetic native Windows launch and A/B; not a Chromium headless test.
import assert from "node:assert/strict";
import { cpSync, existsSync, mkdirSync, readFileSync, writeFileSync, appendFileSync } from "node:fs";
import { execFile, spawn } from "node:child_process";
import { promisify } from "node:util";
import { setTimeout as sleep } from "node:timers/promises";
import { deflateSync } from "node:zlib";
import { dirname,join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const dir=dirname(fileURLToPath(import.meta.url));
const base=process.env.MYCEL_QA_ROOT;
assert(base && existsSync(join(base,"qa-runner-fixture-marker")), "Not a disposable fixture");
const mode=process.argv[2];
const summary=process.env.GITHUB_STEP_SUMMARY;
const note=s=>{console.log(s);if(summary)appendFileSync(summary,s+"\n");};
const password="QA-local-synthetic-passphrase-056";
const run=promisify(execFile);

// Lossless deterministic synthetic images, no fixture files from real accounts.
function png(n){
  const table=Array.from({length:256},(_,i)=>{
    for(let b=0;b<8;b++)i=(i>>>1)^((i&1)?0xedb88320:0);return i;
  });
  const chunk=(name,buf)=>{
    const type=Buffer.from(name), bytes=Buffer.concat([type,buf]), head=Buffer.alloc(4), crc=Buffer.alloc(4);
    let x=0xffffffff;
    for(const b of bytes)x=(x>>>8)^table[(x^b)&255];
    head.writeUInt32BE(buf.length);
    crc.writeUInt32BE((x^0xffffffff)>>>0);
    return Buffer.concat([head,bytes,crc]);
  };
  const w=720,h=540,head=Buffer.alloc(13),row=3*w+1,c=Buffer.alloc(row*h);
  head.writeUInt32BE(w);
  head.writeUInt32BE(h,4);
  head[8]=8;
  head[9]=2;
  for(let y=0;y<h;y++){
    for(let x=0;x<w;x++){
      const i=y*row+1+x*3, inner=(x-260-n*5)**2+(y-250)**2<148**2;
      c[i]=inner?60+n*5:170;c[i+1]=inner?45+n*4:145;c[i+2]=inner?150:110;
    }
  }
  return Buffer.concat([Buffer.from([137,80,78,71,13,10,26,10]),chunk("IHDR",head),
    chunk("IDAT",deflateSync(c)),chunk("IEND",Buffer.alloc(0))]);
}

if(mode==="images"){
  const folder=join(base,"images");
  mkdirSync(folder,{recursive:true});
  for(let i=0;i<36;i++)writeFileSync(join(folder,"portrait-"+i+".png"),png(i));
  process.exit(0);
}
assert(process.platform==="win32", "Native Windows runner required");
const preflight=mode==="preflight";
const relay=preflight?"":readFileSync(join(base,"relay.txt"),"utf8").trim();
assert(preflight||/^http:\/\/127\.0\.0\.1:\d+$/.test(relay), "Fixture relay not strictly loopback");
const ports={n:9851};
const appPort=Number(process.env.MYCEL_QA_LOCAL_CDP_PORT);
assert(preflight||appPort===9867, "Unexpected test-only port configuration");
const p5=process.env.MYCEL_CONTROL_EXE;
const p6=process.env.MYCEL_CANDIDATE_EXE;
const p0=process.env.MYCEL_EMPTY_EXE;
assert((preflight?[p0]:[p5,p6,p0]).every(existsSync), "Native executable not present");
const cfmt=v=>(v>>>0).toString(16).padStart(8,"0");
const alive=s=>!!s.child.pid && s.child.exitCode===null&&!s.child.signalCode;
const latest=()=>performance.now();
async function waitFor(test, limit, label){
  const deadline=Date.now()+limit;
  while(Date.now()<deadline){
    try{const value=await test();if(value)return value;}catch{}
    await sleep(185);
  }
  throw Error(label);
}

async function sample(s){
  assert(alive(s),"Native process terminated before sample");
  const t=latest();
  const {stdout}=await run("pwsh.exe",["-NoLogo","-NoProfile","-File",join(dir,"windows_counters.ps1"),
    "-RootProcessId",String(s.child.pid),"-UserData",s.ud],{windowsHide:true,timeout:11000});
  const data=JSON.parse(stdout.trim());
  for(const v of data.processes)assert(v.privateSet>0&&v.privateCommit>0);
  assert(data.width>=350&&data.height>=480,"WebView2 host not visible at desktop dimensions");
  assert(data.processes.some(p=>p.role==="browser")&&data.processes.some(p=>p.role==="renderer"));
  return {...data, ms:Math.round(t)};
}

async function stop(s){
  if(!s)return;
  if(alive(s)){
    try{await run("taskkill.exe",["/PID",String(s.child.pid),"/T","/F"],{windowsHide:true,timeout:8500});}catch{}
  }
  if(s.browser)try{await s.browser.close();}catch{}
  await sleep(440);
}

async function open(exe, label, source, blank=false, blankSize){
  const root=join(base,"run-"+label), ud=join(root,"Webview2Data"), lab=join(root,"Profile");
  mkdirSync(ud,{recursive:true});
  if(!blank){
    cpSync(join(base,source),lab,{recursive:true,errorOnExist:true,force:false});
  }
  const port=blank?ports.n++:appPort;
  const uri="http://127.0.0.1:"+port;
  let present=false;
  try{await fetch(uri+"/json/version",{signal:AbortSignal.timeout(1100)});present=true;}catch{}
  assert(!present,"The throwaway loopback port is not exclusively owned by this app launch");
  const blankReady=join(root,"webview-initialization.txt");
  const flags="--remote-debugging-address=127.0.0.1 --remote-debugging-port="+port+" --disable-background-networking";
  const childEnv={...process.env, MYCEL_DIR:lab,WEBVIEW2_USER_DATA_FOLDER:ud,MYCEL_QA_BLANK_READY:blankReady,
    MYCEL_QA_WEBVIEW_OPTIONS:flags, MYCEL_QA_BLANK_WIDTH:blankSize?String(blankSize.width):"",
    MYCEL_QA_BLANK_HEIGHT:blankSize?String(blankSize.height):""};
  // Use the same supported default Evergreen resolver as an installed app.
  delete childEnv.WEBVIEW2_BROWSER_EXECUTABLE_FOLDER;
  // The apps receive identical options via Tauri's per-build QA configuration.
  delete childEnv.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  const child=spawn(exe,[],{windowsHide:false,stdio:"ignore",env:childEnv});
  const s={child,ud,browser:null,port,spawnError:null,exe,started:new Date().toISOString()};
  child.on("error",e=>{s.spawnError=e.code||"spawn-error"});
  try{
    const meta=await waitFor(async()=>{
      if(!alive(s))return false;
      const r=await fetch(uri+"/json/version",{signal:AbortSignal.timeout(1200)});
      return r.ok? await r.json():false;
    },35000,"No native WebView2 CDP endpoint");
    s.version=(meta.Browser||"").match(/\d+\.\d+\.\d+\.\d+/)?.[0];
    assert(s.version,"No actual WebView2 version");
    const browser=await chromium.connectOverCDP(uri,{timeout:12000, noDefaults:true});
    s.browser=browser;
    const context=browser.contexts()[0];
    assert(context,"No native WebView2 browser context");
    s.page=await waitFor(()=>context.pages().find(p=>blank?(p.url()==="about:blank"):/^https?:\/\/tauri\.localhost/.test(p.url())),
      15000,"No app document on native WebView2");
    const page=s.page;
    page.setDefaultTimeout(9500);
    if(!blank){
      await page.route(/.*/,r=>{
        const u=new URL(r.request().url());
        return ["tauri.localhost","ipc.localhost","asset.localhost","127.0.0.1","localhost"].includes(u.hostname)
          ||["data:","blob:"].includes(u.protocol)?r.continue():r.abort();
      });
      await page.evaluate(u=>{
        localStorage.setItem("update_auto","0");
        localStorage.setItem("notify_setup","1");
        localStorage.setItem("n0","0");
        localStorage.setItem("relays",JSON.stringify([u]));
        localStorage.setItem("server",u);
        localStorage.setItem("mailbox","");
      },relay);
      await page.reload({waitUntil:"domcontentloaded"});
      await unlock(page);
    }
    return s;
  }catch(error){
    const exit=s.spawnError||(child.exitCode===null?"active/unknown":cfmt(child.exitCode));
    const phase=String(error?.message||"unknown startup phase").split("\n")[0].slice(0,105);
    const init=blank&&existsSync(blankReady)?readFileSync(blankReady,"utf8").trim().slice(0,55):"no blank readiness";
    try{
      const observed=await sample(s);
      console.log("Native window proof "+label+" "+observed.width+"x"+observed.height+" roles="+observed.processes.map(x=>x.role).sort().join(","));
    }catch(e){
      console.log("No complete native window proof for "+label+"; category "+String(e?.code||e?.name||"unobserved"));
    }
    if(!blank && alive(s)){
      try{
        const {stdout}=await run("pwsh.exe",["-NoLogo","-NoProfile","-File",join(dir,"windows_uia_probe.ps1"),
          "-RootProcessId",String(s.child.pid)],{windowsHide:true,timeout:11000});
        const a=JSON.parse(stdout.trim());
        console.log("Independent native accessibility for "+label+
          ": WebView document "+a.documents+"; masked editor "+a.maskedEditors+
          "; displayed open button "+a.openButtons+"; displayed main menu "+a.mainMenus+".");
      }catch{console.log("Independent native accessibility controls not observable for "+label+".");}
    }
    await stop(s);
    throw Error("Native startup failed for "+label+"; "+phase+"; "+init+"; process "+exit);
  }
}

async function unlock(p){
  const field=p.getByRole("textbox",{name:"Пароль",exact:true}).or(p.locator("#space-password"));
  const main=p.locator(".app");
  await main.or(field).first().waitFor({state:"visible",timeout:18000});
  if(await field.first().isVisible()){
    const remember=p.getByText("Запомнить на этом устройстве",{exact:true});
    if(await remember.isVisible())await remember.click();
    await field.first().fill(password);
    await p.getByRole("button",{name:"Открыть",exact:true}).click();
  }
  await main.waitFor({state:"visible",timeout:16000});
}

async function menu(p){
  await p.locator("button.menu-toggle:visible").first().click();
  return p.locator(".navigation-sheet");
}

async function jump(p, name){
  const row=p.locator(".chat-index .chat-row").filter({hasText:name}).first();
  await row.click();
  await p.locator(".chat .bar").getByText(name,{exact:true}).first().waitFor({state:"visible"});
}
function rapidTheme(p, count) {
  return p.evaluate(async count=>{
    const change=document.querySelector(".navigation-sheet [role=switch]");
    if(!(change instanceof HTMLButtonElement))throw Error("Missing real UI theme switch");
    const seen=[];
    for(let i=0;i<count;i++){
      change.click();
      await new Promise(r=>setTimeout(r,10));
      seen.push(change.getAttribute("aria-checked"));
    }
    if(seen.length!==count||!seen.includes("true")||!seen.includes("false"))throw Error("No actual theme transitions");
  },count);
}
const mib=v=>+(v/1048576).toFixed(1);
const med=xs=>[...xs].sort((a,b)=>a-b)[Math.floor(xs.length/2)];

async function memory(){
  const tests=[];
  const validStages=["cold_unlocked","warm_idle","light_chat","media_chat"];
  const pass=[];
  let geometry;
  for(let round=1;round<=3;round++){
    const order=round===2?["candidate","control"]:["control","candidate"];
    for(const cohort of order){
      let s,phase="launch-and-unlock";
      const snap=async(stage)=>{
        phase=stage;
        const row={cohort,stage,round,version:s.version,...await sample(s)};
        if(!geometry)geometry={width:row.width,height:row.height};
        assert.equal(row.width+"x"+row.height,geometry.width+"x"+geometry.height,"App native geometry was not matched");
        tests.push(row);
        // A private checkpoint preserves completed stages independently of the
        // remainder. Publish aggregate numbers only after all pairs match.
        writeFileSync(join(base,"memory-partial-private.json"),JSON.stringify(tests));
        console.log("Verified memory state "+cohort+" round "+round+" / "+stage);
      };
      try{
        s=await open(cohort==="control"?p5:p6,"mem-"+cohort+"-"+round,"memory");
        await snap("cold_unlocked");
        await sleep(9000);
        await snap("warm_idle");
        phase="text-chat-render";
        await jump(s.page,"QA Light");
        await s.page.getByText("QA text message 17",{exact:false}).last().waitFor({state:"visible"});
        await sleep(1500);
        await snap("light_chat");
        phase="media-chat-render";
        await jump(s.page,"QA Media");
        await s.page.waitForFunction(()=>[...document.querySelectorAll(".chat .photo img")].some(i=>i.complete&&i.naturalWidth>0),{},{timeout:18000});
        await sleep(1500);
        await snap("media_chat");
        pass.push(cohort+":"+round);
      }catch(error){
        console.error("Incomplete paired state "+cohort+" round "+round+" / "+phase);
        if(s)await processEvidence(s,"paired "+cohort+" / "+phase);
        throw error;
      }finally{await stop(s);}
    }
    let empty;
    try{
      empty=await open(p0,"blank-"+round,"",true,geometry);
      await sleep(2300);
      const row={cohort:"blank",stage:"empty",round,version:empty.version,...await sample(empty)};
      assert.equal(row.width+"x"+row.height,geometry.width+"x"+geometry.height,"Empty WebView2 client geometry was not matched");
      tests.push(row);
      writeFileSync(join(base,"memory-partial-private.json"),JSON.stringify(tests));
    }finally{await stop(empty);}
  }
  const versions=new Set(tests.map(x=>x.version));
  assert.equal(pass.length,6,"Unpaired native app measurements");
  assert.equal(versions.size,1,"WebView2 runtime differed");
  assert.equal(tests.length,27,"Incomplete same-runner memory trial");
  note("Matched WebView2 runtime: "+[...versions][0]+", native client: "+geometry.width+"x"+geometry.height+", 3 paired runs per version.");
  note("| Stage / cohort | Host private WS MiB | WebView2 group private WS MiB | Host private commit MiB | WebView2 group private commit MiB |");
  note("|---|---:|---:|---:|---:|");
  for(const stage of ["empty",...validStages]){
    for(const cohort of stage==="empty"?["blank"]:["control","candidate"]){
      const rows=tests.filter(t=>t.stage===stage&&t.cohort===cohort);
      assert.equal(rows.length,3);
      const total=(row,host,field)=>row.processes.filter(p=>(p.role==="host")===host).reduce((s,p)=>s+p[field],0);
      note("| "+stage+" / "+cohort+" | "+[[true,"privateSet"],[false,"privateSet"],[true,"privateCommit"],[false,"privateCommit"]]
        .map(([h,f])=>mib(med(rows.map(r=>total(r,h,f))))).join(" | ")+" |");
    }
  }
  note("EX2 per-process counters collected externally. Same engine, geometry, loopback-only test flags and synthetic history. No profiler or memory instrumentation inside the app. No theme changes or live linked peer in these paired stages.");
}

async function processEvidence(s,label){
  await sleep(850);
  const state=alive(s)?"still running":"exit="+(s.child.exitCode===null?"unknown":"0x"+cfmt(s.child.exitCode));
  const evidence={label, appPid:s.child.pid, state, categories:[],time:new Date().toISOString()};
  try{
    const {stdout}=await run("pwsh.exe",["-NoLogo","-NoProfile","-File",join(dir,"windows_event_probe.ps1"),
      "-RootProcessId",String(s.child.pid),"-StartUtc",s.started,"-FixtureExecutable",s.exe],
      {windowsHide:true,timeout:12000});
    evidence.categories=JSON.parse(stdout.trim())?.categories||[];
  }catch{
    evidence.eventProbeUnavailable=true;
  }
  appendFileSync(join(base,"windows-native-categories-private.jsonl"),JSON.stringify(evidence)+"\n");
  const kinds=evidence.categories.map(v=>v.module+"/"+v.code);
  note("Native host for "+label+": PID "+evidence.appPid+", "+state+
    (kinds.length?", matched Application Error category "+kinds.join(","):", no PID-matched Application Error observed")+
    (evidence.eventProbeUnavailable?" (probe unavailable)":"")+".");
  return evidence;
}

async function stress(){
  // Explicitly separate from the paired benchmark and linked-peer test. Use
  // the same local history; report DOM detachment as inconclusive while live.
  let failures=0;
  for(const cohort of ["control","candidate"]){
    let s,phase="launch";
    try{
      s=await open(cohort==="control"?p5:p6,"stress-"+cohort,"memory");
      phase="open media before theme action";
      await jump(s.page,"QA Media");
      await s.page.waitForFunction(()=>[...document.querySelectorAll(".chat .photo img")].some(i=>i.complete&&i.naturalWidth>0),{},{timeout:18000});
      await menu(s.page);
      phase="real theme handler stress";
      await rapidTheme(s.page,80);
      await sleep(950);
      assert(alive(s),"Host no longer runs after theme stress");
      note("PASS Windows "+cohort+" local media theme workload: 80 theme actions, host still running.");
      await processEvidence(s,cohort+" after local media theme stress");
    }catch(e){
      failures++;
      note("Windows "+cohort+" local stress stopped at "+phase+": "+String(e.message).split("\n")[0].slice(0,150));
      if(s)await processEvidence(s,cohort+" during "+phase);
    }finally{await stop(s);}
  }
  assert.equal(failures,0,"Local theme stress did not pass both versions; it is not a paired memory measurement");
}

async function features(){
  let s;
  try{
    s=await open(p6,"candidate-local-ui","memory");
    const page=s.page;
    await jump(page,"QA Light");
    const sheet=await menu(page);
    await sheet.getByRole("button",{name:"Настройки",exact:true}).click();
    const dialog=page.locator(".settings-dialog");
    await dialog.waitFor({state:"visible"});
    const viewport=await page.evaluate(()=>({w:innerWidth,h:innerHeight}));
    await waitFor(async()=>{
      const wh=await dialog.boundingBox();
      return wh&&Math.abs(2*wh.x+wh.width-viewport.w)<=3&&Math.abs(2*wh.y+wh.height-viewport.h)<=3;
    },3500,"Uncentered native modal");
    assert.equal(await dialog.getByRole("button",{name:"Закрыть настройки",exact:true}).count(),1);
    await dialog.getByRole("button",{name:/^Уведомления/}).click();
    const sound=dialog.getByRole("checkbox",{name:"Звук входящих сообщений"});
    const originalSound=await sound.isChecked();
    await sound.setChecked(!originalSound);
    assert.equal(await sound.isChecked(),!originalSound);
    await sound.setChecked(originalSound);
    await dialog.getByRole("button",{name:"Закрыть настройки",exact:true}).click();
    await dialog.waitFor({state:"detached"});
    assert(alive(s)&&await page.locator(".chat .bar").getByText("QA Light",{exact:true}).isVisible());
    note("PASS Windows centered settings, one internal close leaves chat open, real incoming notification preference; OS audio was not measured.");

    let drawer=await menu(page);
    await drawer.locator("button.sheet-profile").click();
    const form=dialog.locator("form.profile").first();
    await form.locator('input[type=file]').setInputFiles(join(base,"images","portrait-11.png"));
    await form.getByAltText("Фото профиля").waitFor({state:"visible"});
    await form.getByRole("button",{name:"Сохранить профиль",exact:true}).click();
    await form.getByText("Сохранено",{exact:true}).waitFor({state:"visible"});
    await form.getByRole("button",{name:/Убрать фото/}).click();
    await form.getByRole("button",{name:"Сохранить профиль",exact:true}).click();
    await form.getByText("Сохранено",{exact:true}).waitFor({state:"visible"});
    assert.equal(await form.getByAltText("Фото профиля").count(),0);
    await dialog.getByRole("button",{name:"Закрыть настройки",exact:true}).click();
    note("PASS native app upload normalization, save and removal through real profile IPC.");

    drawer=await menu(page);
    await drawer.getByRole("button",{name:"Аккаунты",exact:true}).click();
    await drawer.locator(".account-option:not([aria-current=true])").filter({hasNotText:"Добавить аккаунт"}).first().click();
    await unlock(page);
    const active=await page.evaluate(()=>window.__TAURI_INTERNALS__.invoke("status"));
    assert.equal(active.current,"beta");
    assert.equal(await page.locator(".chat-index").getByText("QA Light",{exact:true}).count(),0);
    assert(alive(s));
    note("PASS Windows switch to second encrypted account, no stale chat from the first profile.");
  }finally{await stop(s);}
}

try{
  assert(["features","memory","stress","preflight"].includes(mode));
  if(mode==="preflight"){
    let s;
    try{
      s=await open(p0,"standalone-probe","",true);
      const proof=await sample(s);
      note("PASS real Evergreen blank window, CDP and EX2 process metrics: WebView2 "+s.version+" "+proof.width+"x"+proof.height);
    }finally{await stop(s);}
  }else{
    await (mode==="features"?features():mode==="stress"?stress():memory());
  }
}catch(e){
  const short=String(e?.message||"No details").split("\n")[0].slice(0,260);
  console.error("Windows native QA did not pass: "+short);
  process.exitCode=1;
}
