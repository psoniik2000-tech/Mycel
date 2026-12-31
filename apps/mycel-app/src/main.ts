import "./dev-mock";
import "@fontsource/inter/400.css";
import "@fontsource/inter/500.css";
import "@fontsource/inter/600.css";
import "./styles.css";
import {invoke} from "@tauri-apps/api/core";
import {listen} from "@tauri-apps/api/event";
import {getVersion} from "@tauri-apps/api/app";
import {open, save, ask, message} from "@tauri-apps/plugin-dialog";
import {getCurrent,onOpenUrl} from "@tauri-apps/plugin-deep-link";
import morphdom from "morphdom";
import init,{dispatch} from "../ui/pkg/mycel_ui";
import {rtcEffect,rtcRequest,initRTC,rtcPatched} from "./rtc";
import {mediaRequest,mediaPatched,initMedia} from "./media-bridge";
import {prepareSendSound,playSendSound} from "./message-sound";
import {css} from "./wall";
import {EMOJI} from "./emoji";
import {STICKERS} from "./sticker-sets";
import.meta.glob("../ui/src/*.css",{eager:true});
const el=(id:string)=>document.getElementById(id);
const send=(name:string,data:any={})=>dispatch(name,JSON.stringify(data??null)).catch(console.error);
const browser=import.meta.env.DEV && location.protocol.startsWith("http") && !("__TAURI__" in window) && location.hostname==="localhost" && !navigator.userAgent.includes("Tauri");
const get=(k:string)=>localStorage.getItem(k);
function appearance(){
 const root=document.documentElement;
 root.dataset.theme=get("theme")??"system";root.dataset.accent=get("accent")??"amber";
 root.dataset.motion=get("animations")==="off"?"off":"on";
 root.style.setProperty("--msg-size",Math.min(24,Math.max(12,Number(get("msg_size"))||15))+"px");
 for(const side of ["light","dark"] as const)root.style.setProperty("--wall-"+side,css(side,get("wall_"+side)??""));
}
function draft(){return el("draft") as HTMLTextAreaElement|null}
function resize(){
 const t=draft(); if(!t)return;
 t.style.height="auto";t.style.height=t.scrollHeight+"px";
 t.form?.classList.toggle("has-text",!!t.value.trim());
}
function patch(part:string,markup:string){
 const box=el(part);if(!box)return;
 const list=el("messages"), atEnd=!list||list.scrollHeight-list.scrollTop-list.clientHeight<70;
 const dest=box.cloneNode(false) as HTMLElement;dest.innerHTML=markup;
 morphdom(box,dest,{childrenOnly:true,onBeforeElUpdated(from,to){
   if(from.id && from.id===to.id && from.hasAttribute("data-keep"))return false;
   if(from.isEqualNode(to))return false;
   if(from===document.activeElement && from.matches("input,textarea,select") && from.id===to.id)return false;
   return true;
 }});
 if(["stage","thread","dialog"].includes(part)){
   resize();
   if(atEnd&&part!=="dialog"){const l=el("messages");if(l)l.scrollTop=l.scrollHeight}
   mediaPatched(part);
 }
 if(part.startsWith("media-"))mediaPatched(part);
 if(["phone","dialog"].includes(part))rtcPatched();
}

const shrink = async (f: File) => {
  const img = await createImageBitmap(f);
  const k = Math.min(1, 1600 / Math.max(img.width, img.height));
  const c = document.createElement("canvas");
  c.width = Math.round(img.width * k);
  c.height = Math.round(img.height * k);
  c.getContext("2d")!.drawImage(img, 0, 0, c.width, c.height);
  img.close();
  return c.toDataURL("image/jpeg", 0.8);
};


async function pickFile(photo:boolean){
 const f=await new Promise<File|undefined>(resolve=>{
  const input=document.createElement("input");input.type="file";
  if(photo)input.accept="image/*";
  input.oncancel=()=>resolve(undefined);input.onchange=()=>resolve(input.files?.[0]);input.click();
 });
 if(!f)return null;
 return photo?shrink(f):invoke("stash",new Uint8Array(await f.arrayBuffer()),{headers:{name:encodeURIComponent(f.name)}});
}
async function request(command:string,payload:string){
 const d=JSON.parse(payload);
 async function run(){
   if(command.startsWith("$media-"))return mediaRequest(command,d);
   if(command.startsWith("$rtc-"))return rtcRequest(command,d);
   switch(command){
    case "$copy":return navigator.clipboard.writeText(d.text);
    case "$confirm":return browser?confirm(d.text):ask(d.text,{title:"Mycel",okLabel:"Да",cancelLabel:"Отмена"});
    case "$alert":return browser?alert(d.text):message(d.text,{title:"Mycel"});
    case "$open":return open(d.options??d);
    case "$save":return save(d.options??d);
    case "$wallpaper":return pickFile(true);
    case "$backupFile":return pickFile(false);
    case "$version":return getVersion();
    case "$scan":{
      const bs=await import("@tauri-apps/plugin-barcode-scanner");
      if(await bs.requestPermissions()!=="granted")throw Error("Нет доступа к камере");
      localStorage.setItem("scanning","1");
      try{return (await bs.scan({formats:[bs.Format.QRCode]})).content}finally{localStorage.removeItem("scanning")}
    }
    default:return invoke(command,d??{});
   }
 }
 try{return JSON.stringify((await run())??null)}catch(e:any){throw String(e?.message??e)}
}
const fmt=new Intl.DateTimeFormat("ru",{hour:"2-digit",minute:"2-digit"});
function effect(name:string,payload:string):string{
 const d=JSON.parse(payload);
 switch(name){
   case "auth-link":{const t=el("auth-link") as HTMLInputElement;if(t)t.value=d.link;break}
   case "reload":location.reload();break;
   case "dark":return getComputedStyle(document.documentElement).colorScheme==="dark"?"1":"0";
   case "appearance":appearance();break;
   case "forget":for(const k of Object.keys(localStorage))if(k.startsWith("draft:"+d.space+":"))localStorage.removeItem(k);break;
   case "time":return fmt.format(d.ts);
   case "date":return new Date(d.ts).toLocaleDateString("ru",{day:"numeric",month:"short",year:"numeric"});
   case "emoji":return JSON.stringify(d.stickers?STICKERS:EMOJI);
   case "sound":playSendSound();break;
   case "focus":el(d.id)?.focus();break;
   case "draft":{const t=draft();if(t){t.value=d.text;resize();t.focus()}break}
   case "jump":{const m=el("m-"+d.id);m?.scrollIntoView({block:"center"});m?.classList.add("flash");setTimeout(()=>m?.classList.remove("flash"),1200);break}
   case "bottom":{const l=el("messages");if(l)l.scrollTop=l.scrollHeight;break}
   default:return rtcEffect(name,d);
 }
 return "";
}
Object.assign(globalThis,{mycel:{request,patch,effect,now:Date.now,storage:get,
 save(k:string,v?:string){try{if(v==null)localStorage.removeItem(k);else localStorage.setItem(k,v)}catch{void send("toast",{text:"Хранилище заполнено"})}},
 later:(n:string,s:string,ms:number)=>setTimeout(()=>void dispatch(n,s),ms)}});
function fields(t:HTMLElement){
 const f=t.closest("form"), d:Record<string,any>={...f?.dataset};
 if(f)for(const e of Array.from(f.elements) as HTMLInputElement[]){
   if(!e.name||e.disabled||e.type==="radio"&&!e.checked)continue;
   d[e.name]=e.type==="checkbox"?e.checked:e.type==="datetime-local"?Date.parse(e.value):e.value;
 }
 return {...d,...t.dataset};
}
function fire(t:HTMLElement,action:string){
 const d=fields(t);
 if(t instanceof HTMLInputElement||t instanceof HTMLTextAreaElement||t instanceof HTMLSelectElement){
   d.value=t.value;if(t instanceof HTMLInputElement)d.checked=t.checked;
 }
 if(action==="chat-send")prepareSendSound();
 void send(action,d);
}
document.addEventListener("click",e=>{
 const target=e.target as Element;
 const t=target.closest<HTMLElement>("[data-act]");
 if(t&&!(t.classList.contains("modal")&&t!==target)){fire(t,t.dataset.act!);return}
 if(target.classList.contains("modal"))void send("close");
});
document.addEventListener("submit",e=>{e.preventDefault();const f=e.target as HTMLFormElement;if(f.dataset.submit)fire(f,f.dataset.submit)});
for(const type of ["input","change"] as const)document.addEventListener(type,e=>{
 const t=e.target as HTMLElement;if(t.id==="draft")resize();
 const act=t.dataset[type];if(act)fire(t,act)
});
document.addEventListener("contextmenu",e=>{
 const t=(e.target as Element).closest<HTMLElement>("[data-context]");
 if(t){e.preventDefault();fire(t,t.dataset.context!)}
});
addEventListener("keydown",e=>{
 if(e.key==="Escape")void send("back");
 if(e.key==="Enter"&&!e.shiftKey&&!e.isComposing&&e.target===draft()&&!/Android/.test(navigator.userAgent)){
   e.preventDefault();draft()?.form?.requestSubmit()
 }
 if((e.ctrlKey||e.metaKey)&&["+","=","-","_","0"].includes(e.key))e.preventDefault();
});
addEventListener("wheel",e=>e.ctrlKey&&e.preventDefault(),{passive:false});
let idle=false, timer=0;
const state=()=>({visible:!document.hidden,focused:document.hasFocus(),idle,android:/Android/.test(navigator.userAgent),windows:/Windows/.test(navigator.userAgent)});
function attention(){void send("attention",state())}
function activity(){
 if(idle){idle=false;attention()}
 clearTimeout(timer);timer=window.setTimeout(()=>{idle=true;attention()},300000);
}
function link(url:string){
 if(/^mycel:\/\/notification\/?\?/.test(url)){
  const d=Object.fromEntries(new URL(url).searchParams);
  if(/^(?:[0-9a-f]{8})?$/.test(d.chat)&&/^[0-9a-f]{64}$/.test(d.message))void send("notification",d)
 }else if(/^mycel:\/\/(join|contact)\//.test(url)&&get("joined")!==url)void send("auth-link",{link:url});
}
async function boot(){
 appearance();await init();
 initRTC(send);initMedia(send);
 for(const name of ["call","message","changed","history-changed","status","typing","scheduled-changed","message-alert","dismiss-alert","update-progress"]){
   await listen(name,e=>void send(name,e.payload));
 }
 await send("boot",state());
 addEventListener("focus",()=>{activity();attention()});addEventListener("blur",attention);
 document.addEventListener("visibilitychange",attention);
 for(const name of ["keydown","pointerdown","wheel","touchstart"])addEventListener(name,activity,{passive:true});
 activity();
 await onOpenUrl(urls=>urls.forEach(link)).catch(()=>{});
 (await getCurrent().catch(()=>null))?.forEach(link);
 if(state().android){
  history.pushState(null,"");addEventListener("popstate",async()=>{
    if(get("scanning")){await (await import("@tauri-apps/plugin-barcode-scanner")).cancel()}
    else await send("back");
    history.pushState(null,"");
  });
 }
}
boot().catch(e=>{console.error(e);el("stage")!.textContent="Ошибка запуска Mycel. "+String(e)});
