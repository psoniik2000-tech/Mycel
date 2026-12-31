// Browser codecs, file pickers and pointer capture. Rust owns the views and actions.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { listen } from "@tauri-apps/api/event";
import { decode } from "blurhash";
import { analyzeVoice, record, recordNative, type Recording, CIRCLE, VOICE } from "./capture";
import { didPlay, waveBlob } from "./voice-audio";
import { loadVoice } from "./call";

let send: (event:string,data?:any)=>void;
const el = (s:string) => document.querySelector<HTMLElement>(s);
const owner = () => el(".media-buttons")?.dataset;
const current = (d:any) => owner()?.space === d.space && owner()?.chat === d.chat;
const warn = (e:unknown) => send("toast",{text:String(e)});
const clock = (s:number) => Math.floor(s/60)+":"+String(Math.floor(s%60)).padStart(2,"0");
const asset = (path:string) => path.startsWith("blob:") ? path : convertFileSrc(path);
async function samples(path:string,hz:number) {
  const data = await invoke<ArrayBuffer>("read_media",{path});
  const a = await new OfflineAudioContext(1,1,hz).decodeAudioData(data);
  return a.getChannelData(0);
}

// Keep real playback independent of message refreshes and delivery ticks.
const player = new Audio();
let active = "", indexed = "", reported = false, seekNo = 0, manualEnd = false;
let prepare: Promise<void> | undefined;
const voice = (id=active) => document.getElementById("media-"+id)?.querySelector<HTMLElement>(".voice");
const length = () => Number.isFinite(player.duration) && player.duration>0 ? player.duration : Number(voice()?.dataset.duration||0)/1000;
const reset = () => {
  active = ""; seekNo++; prepare=undefined; reported=manualEnd=false;
  player.pause(); player.removeAttribute("src"); player.load();
  if(indexed) URL.revokeObjectURL(indexed);
  indexed="";
};
function report() {
  if(!active || reported || !voice()?.dataset.report || !didPlay(player,length()*1000)) return;
  reported=true;
  const id=active;
  void invoke("mark_voice_played",{id}).catch(()=>{if(active===id)reported=false});
}
function meter(preview?:number) {
  const box=voice(); if(!box)return;
  const len=length(), pos=preview??player.currentTime, ratio=Math.min(1,pos/(len||1));
  const range=box.querySelector<HTMLInputElement>("input")!;
  if(!range)return;
  const bars=box.querySelectorAll("i");
  bars.forEach((v,i)=>v.classList.toggle("done",(i+.5)/bars.length<=ratio));
  box.querySelector<HTMLElement>(".wave-pin")!.style.left=(100*ratio)+"%";
  range.max=String(Math.round((len||1)*1000));range.value=String(Math.round(pos*1000));
  const time=clock(pos)+" / "+(len?clock(len):"–:––");
  range.setAttribute("aria-valuetext",time);
  box.querySelector(".voice-time")!.textContent=time;
  box.classList.toggle("listening",!player.paused);
  const b=box.querySelector<HTMLButtonElement>(".play")!;
  b.title=player.paused?"Воспроизвести голосовое":"Пауза";b.setAttribute("aria-label",b.title);
  const speed=box.querySelector<HTMLElement>(".rate")!;
  speed.textContent=player.playbackRate+"×";speed.setAttribute("aria-label","Скорость "+speed.textContent);
}
function select(id:string) {
  if(active===id)return;
  const v=voice(id); if(!v)return;
  if(active){player.pause();meter();report();reset()}
  active=id;player.src=asset(v.dataset.assetPath!);
  player.playbackRate=1;
  const out=loadVoice().out;
  if(typeof player.setSinkId==="function") void player.setSinkId(out).catch(()=>player.setSinkId("")).catch(warn);
}
function play() {
  manualEnd=false;
  void player.play().catch(()=>warn("Не удалось воспроизвести запись"));
}
async function seek(target:number,relative:boolean,resume:boolean) {
  const v=voice(); if(!v)return;
  const seq=++seekNo, id=active, path=v.dataset.assetPath!, rate=player.playbackRate;
  const ranges=player.seekable;
  const native=Number.isFinite(player.duration)&&ranges.length>0&&ranges.end(ranges.length-1)+.1>=(relative?target*length():target);
  player.pause();v.classList.add("seeking");
  try {
    if(!indexed && Number(v.dataset.bytes)<=16<<20 && length()<=1800 && (!native||!length()||v.dataset.mime?.includes("webm"))) {
      try {
        await (prepare??=samples(path,24000).then(pcm=>{
          if(id!==active)return;
          indexed=URL.createObjectURL(waveBlob(pcm,24000));
          player.src=indexed;player.load();player.playbackRate=rate;
          v.dataset.duration=String(pcm.length/24);
        }).finally(()=>{if(id===active)prepare=undefined}));
      } catch(e) { if(!native)throw e; }
    }
    if(seq!==seekNo)return;
    const len=length();if(!len)throw Error();
    const dst=Math.min(len,Math.max(0,relative?target*len:target));
    manualEnd=dst>=len;player.currentTime=dst;
    if(resume&&!manualEnd)play();
  } catch {
    if(seq===seekNo){if(resume)play();warn("Не удалось перемотать запись");}
  } finally { if(seq===seekNo){v.classList.remove("seeking");meter()} }
}

function seekEvents(v:HTMLElement) {
  const slider=v.querySelector<HTMLInputElement>(".wave input")!;
  let drag:number|undefined, resume=false;
  const fraction=(e:PointerEvent)=>{
    const r=slider.getBoundingClientRect();
    return Math.max(0,Math.min(1,(e.clientX-r.left)/Math.max(1,r.width)));
  };
  slider.onpointerdown=e=>{
    if(!e.isPrimary||e.button!==0||v.classList.contains("seeking"))return;
    e.preventDefault();e.stopPropagation();select(v.dataset.mid!);
    slider.focus({preventScroll:true});slider.setPointerCapture(e.pointerId);
    drag=e.pointerId;resume=!player.paused;player.pause();v.classList.add("dragging");
    meter(fraction(e)*(length()||1));
  };
  slider.onpointermove=e=>{if(drag===e.pointerId)meter(fraction(e)*(length()||1))};
  slider.onpointerup=slider.onpointercancel=slider.onlostpointercapture=(e:PointerEvent)=>{
    if(drag!==e.pointerId)return;
    drag=undefined;v.classList.remove("dragging");
    if(e.type==="pointerup")void seek(fraction(e),true,resume);else if(resume)play();
  };
  slider.oninput=()=>{if(drag===undefined){select(v.dataset.mid!);void seek(slider.valueAsNumber/Number(slider.max),true,!player.paused)}};
  slider.onkeydown=e=>{
    const jumps:Record<string,number>={ArrowLeft:-5,ArrowRight:5,ArrowDown:-1,ArrowUp:1,Home:-Infinity,End:Infinity};
    if(e.key===" "||e.key==="Enter"){e.preventDefault();send("media-play",{id:v.dataset.mid});return}
    if(!(e.key in jumps))return;
    e.preventDefault();select(v.dataset.mid!);void seek(player.currentTime+jumps[e.key],false,!player.paused);
  };
}

let recording:Recording|undefined, recOwner:any, recTimer=0, token=0, locked=false, hold=0, pressed=false;
let levelCtx:AudioContext|undefined;
function recUI() {
  const root=el(".media-buttons");if(!root)return;
  const live=!!recording, video=root.querySelector<HTMLVideoElement>(".live.circle")!;
  root.classList.toggle("recording-now",live);root.classList.toggle("locked",locked);
  root.querySelector(".mic")!.classList.toggle("live",live);
  root.querySelector<HTMLElement>(".recording")!.hidden=!live;
  root.querySelector<HTMLElement>(".lock-tip")!.hidden=!live||locked;
  video.hidden=!live||!recOwner?.video;
  if(video.srcObject!==(recording?.stream??null))video.srcObject=recording?.stream??null;
}
const buzz=(ms:number)=>{if(/Android/.test(navigator.userAgent))void invoke("vibrate",{ms}).catch(()=>{})};
async function start(d:any) {
  if(token!==d.token||!current(d)||recording)return;
  const v=loadVoice();
  const web=()=>record(d.video,navigator.mediaDevices.getUserMedia({
    audio:{...VOICE.audio,deviceId:v.mic?{exact:v.mic}:undefined},
    video:d.video?{...CIRCLE.video,deviceId:v.cam?{exact:v.cam}:undefined}:false,
  }));
  const r=await (d.android&&!d.video&&!v.mic?recordNative().catch(web):web());
  if(token!==d.token||!current(d)){await r.cancel();return}
  recording=r;recOwner=d;buzz(30);recUI();
  let last=-3000;
  const an=r.stream?(levelCtx=new AudioContext()).createAnalyser():undefined;
  if(an&&r.stream){an.fftSize=512;levelCtx!.createMediaStreamSource(r.stream).connect(an)}
  const buf=new Float32Array(512);
  recTimer=window.setInterval(async()=>{
    const ms=performance.now()-r.started;
    if(d.video&&ms>=60000){send("media-finish");return}
    if(!d.video&&ms-last>=3000){last=ms;void invoke("typing",{chat:d.chat,voice:true}).catch(()=>{})}
    const t=el(".rec-time");if(t)t.textContent=clock(ms/1000)+","+Math.floor(ms/100)%10;
    let level=0;
    if(an){an.getFloatTimeDomainData(buf);level=Math.min(1,Math.sqrt(buf.reduce((s,n)=>s+n*n,0)/512)*4)}
    else if(r.level)level=await r.level().catch(()=>0);
    const halo=el(".mic .halo");if(halo&&r===recording)halo.style.transform="scale("+(1+.25*level)+")";
  },100);
}
async function finish(d:any) {
  const r=recording,old=recOwner;
  token++;pressed=locked=false;clearInterval(recTimer);clearTimeout(hold);
  recording=undefined;recOwner=undefined;recUI();void levelCtx?.close();levelCtx=undefined;
  if(!r)return;
  const ms=Math.floor(performance.now()-r.started);
  if(!d.send||ms<500||!current(old)){await r.cancel();buzz(45);return}
  const blob=await r.stop();if(!blob.size)return;
  const info=old.video?undefined:await analyzeVoice(blob);
  const duration=info?.duration??ms;
  const body=new Uint8Array(await blob.arrayBuffer());
  if(duration<500||!current(old))return;
  buzz(25);
  return invoke("send_rec",body,{headers:{chat:old.chat,kind:old.video?"videonote":"voice",mime:r.mime,duration:String(duration),wave:(info?.wave??[]).join(",")}});
}

let speech:Promise<unknown>=Promise.resolve();
export async function mediaRequest(cmd:string,d:any) {
  switch(cmd){
    case "$media-pick":el("#media-files")?.click();break;
    case "$media-start":return start(d);
    case "$media-finish":return finish(d);
    case "$media-play":select(d.id);if(active===d.id)player.paused?play():player.pause();break;
    case "$media-rate":select(d.id);player.playbackRate=player.playbackRate===1?1.5:player.playbackRate===1.5?2:1;meter();break;
    case "$media-circle":{
      const v=document.getElementById("media-"+d.id)?.querySelector<HTMLVideoElement>("video.circle");if(!v)return;
      if(v.muted){v.muted=v.loop=false;v.currentTime=0;await v.play()}else if(v.paused)await v.play();else v.pause();
      break;
    }
    case "$media-transcribe":{
      const job=speech.then(async()=>{
        const pcm=await samples(d.path,16000);
        if((await invoke<{current:string}>("status")).current!==d.space||!document.getElementById("media-"+d.id))throw Error("Чат закрыт");
        return invoke("transcribe",new Uint8Array(pcm.buffer,pcm.byteOffset,pcm.byteLength),{headers:{id:d.id,model:d.model}});
      });
      speech=job.catch(()=>{});return job;
    }
  }
}

const visible=new IntersectionObserver(entries=>{
  for(const {target,isIntersecting} of entries){
    if(target instanceof HTMLVideoElement){
      if(target.muted) { if(isIntersecting)void target.play().catch(()=>{});else target.pause(); }
    }else if(isIntersecting&&target.isConnected){
      visible.unobserve(target);
      const {mid:id,auto}= (target as HTMLElement).dataset;
      if(auto)send(auto==="fetch"?"media-download":"media-seen",{id});
    }
  }
});
const seen=new WeakSet<Element>();
const step=(next:boolean)=>el(".viewer "+(next?".next":".prev"))?.click();
function gestures(stage:HTMLElement){
  const image=stage.querySelector("img"), slide=stage.querySelector<HTMLElement>(".slide")!;
  let scale=1,x=0,y=0,left=0,top=0,dx=0,dy=0,tap=0,pinched=false;
  const points=new Map<number,PointerEvent>();
  const zoom=(k:number,px:number,py:number)=>{
    if(!image)return;
    const s=Math.max(1,Math.min(5,scale*k)), w=stage.clientWidth/2,h=stage.clientHeight/2;
    const limit=(v:number,n:number)=>Math.max(-n,Math.min(n,v));
    x=limit(px-w-(px-w-x)*s/scale,w*(s-1));
    y=limit(py-h-(py-h-y)*s/scale,h*(s-1));scale=s;
    image.style.transform="translate("+x+"px,"+y+"px) scale("+scale+")";
  };
  stage.onwheel=e=>{e.preventDefault();zoom(Math.exp(-e.deltaY*.002),e.clientX,e.clientY)};
  stage.onpointerdown=e=>{
    if(e.button!==0||(e.target as Element).closest("button,video"))return;
    if(!points.size){left=e.clientX;top=e.clientY;dx=dy=0;pinched=false}
    points.set(e.pointerId,e);stage.setPointerCapture(e.pointerId);
  };
  stage.onpointermove=e=>{
    const old=points.get(e.pointerId);if(!old)return;
    points.set(e.pointerId,e);
    const other=[...points.values()].find(p=>p.pointerId!==e.pointerId);
    if(other){
      pinched=true;
      const dist=(p:PointerEvent)=>Math.hypot(p.clientX-other.clientX,p.clientY-other.clientY);
      zoom(dist(e)/Math.max(1,dist(old)),(e.clientX+other.clientX)/2,(e.clientY+other.clientY)/2);
    } else if(scale>1){x+=e.clientX-old.clientX;y+=e.clientY-old.clientY;zoom(1,0,0)}
    else if(!pinched){
      dx=e.clientX-left;dy=e.clientY-top;
      slide.style.transform="translate("+dx+"px,"+Math.max(0,dy)+"px)";
    }
  };
  stage.onpointerup=stage.onpointercancel=(e:PointerEvent)=>{
    if(!points.delete(e.pointerId)||points.size)return;
    slide.style.transform="";
    if(e.type==="pointercancel"||pinched)return;
    if(scale===1&&dy>100&&dy>Math.abs(dx))send("media-close");
    else if(scale===1&&Math.abs(dx)>60)step(dx<0);
    else if(Math.hypot(e.clientX-left,e.clientY-top)<10){
      if(tap&&e.timeStamp-tap<300){zoom(scale===1?2:1/scale,e.clientX,e.clientY);tap=0}
      else tap=e.timeStamp;
    }
  };
}
export function mediaPatched(part:string){
  const root=document.getElementById(part);if(!root)return;
  root.querySelectorAll<HTMLImageElement|HTMLVideoElement>("[data-asset]").forEach(v=>{
    const src=asset(v.dataset.asset!)+(v.dataset.poster?"#t=0.1":"");
    if(v.getAttribute("src")!==src)v.setAttribute("src",src);
    if(v instanceof HTMLVideoElement&&v.classList.contains("circle")&&!seen.has(v)){
      seen.add(v);visible.observe(v);
      v.onended=()=>{v.muted=v.loop=true;void v.play().catch(()=>{})};
      v.onkeydown=e=>{if(e.key==="Enter"||e.key===" "){e.preventDefault();v.click()}};
    }
  });
  root.querySelectorAll<HTMLElement>("[data-auto]").forEach(v=>visible.observe(v));
  root.querySelectorAll<HTMLCanvasElement>("canvas[data-blur]").forEach(c=>{
    if(seen.has(c))return;seen.add(c);
    try {const ctx=c.getContext("2d")!,img=ctx.createImageData(32,32);img.data.set(decode(c.dataset.blur!,32,32));ctx.putImageData(img,0,0)} catch { /* Invalid preview: keep the placeholder. */ }
  });
  root.querySelectorAll<HTMLElement>(".voice[data-mid]").forEach(v=>{if(!seen.has(v)){seen.add(v);seekEvents(v)}});
  const stage=root.querySelector<HTMLElement>(".viewer .stage");if(stage)gestures(stage);
  const time=root.querySelector<HTMLElement>("[data-media-time]");if(time)time.textContent=new Date(Number(time.dataset.mediaTime)).toLocaleString("ru");
  if(active){if(voice())meter();else reset()}
  if(recording&&!current(recOwner))send("media-cancel");else recUI();
  const viewer=el(".viewer");
  if(viewer&&!document.getElementById("media-"+viewer.dataset.mid))send("media-close");
}

async function stash(files:File[]){
  const target={...owner()};if(!files.length||!target.space)return;
  const paths=[];
  for(const file of files)paths.push(await invoke<string>("stash",new Uint8Array(await file.arrayBuffer()),{headers:{name:encodeURIComponent(file.name||"image.png")}}));
  if(current(target))send("media-files",{...target,paths});
}
export function initMedia(dispatch:typeof send){
  send=dispatch;
  void listen<any>("stt-segment",e=>send("media-segment",e.payload));
  void listen<any>("stt-progress",e=>send("media-model",e.payload));
  void listen<{id:string,done:number}>("progress",({payload})=>{
    for(const node of document.querySelectorAll<HTMLElement>(".dl[data-mid]")){
      if(node.dataset.mid!==payload.id)continue;
      const pct=Math.min(100,Math.round(100*payload.done/Math.max(1,Number(node.dataset.bytes))));
      node.querySelector("circle")?.setAttribute("stroke-dasharray",Math.max(8,pct)+" 100");
      const t=node.querySelector("[role=status]");if(t)t.textContent=pct+"%";
    }
  });
  for(const ev of ["pause","play","timeupdate","durationchange"]) player.addEventListener(ev,()=>{
    if(!voice()?.matches(".dragging,.seeking"))meter();report();
  });
  player.onended=()=>{
    report();if(manualEnd||!active)return;
    const list=Array.from(document.querySelectorAll<HTMLElement>(".voice[data-mid]"));
    const next=list[list.findIndex(v=>v.dataset.mid===active)+1];
    meter(0);reset();if(next)send("media-play",{id:next.dataset.mid});
  };
  document.addEventListener("change",e=>{
    const input=e.target as HTMLInputElement;
    if(input.id==="media-files"){void stash(Array.from(input.files??[])).catch(warn);input.value=""}
  });
  document.addEventListener("paste",e=>{
    const files=Array.from(e.clipboardData?.files??[]);
    if(files.length&&owner()&&!el("#dialog .modal")){e.preventDefault();void stash(files).catch(warn)}
  });
  void getCurrentWebview().onDragDropEvent(({payload})=>{
    const drop=el(".media-buttons .drop");if(!drop)return;
    drop.hidden=payload.type==="leave"||payload.type==="drop";
    if(payload.type==="drop")send("media-files",{...owner(),paths:payload.paths});
  }).catch(()=>{});
  let startX=0,startY=0,pointer=0;
  document.addEventListener("pointerdown",e=>{
    const mic=(e.target as Element).closest<HTMLElement>(".media-buttons .mic");
    if(!mic||!e.isPrimary||e.button!==0)return;
    e.preventDefault();
    if(locked){send("media-finish");return}
    const target={...owner(),token:++token};
    pressed=true;pointer=e.pointerId;startX=e.clientX;startY=e.clientY;
    mic.setPointerCapture(pointer);
    hold=window.setTimeout(()=>{hold=0;if(pressed)send("media-start",target)},200);
  },true);
  document.addEventListener("pointermove",e=>{
    if(!pressed||e.pointerId!==pointer||!recording)return;
    if(startY-e.clientY>80){locked=true;pressed=false;recUI();buzz(30)}
    else if(startX-e.clientX>120){pressed=false;send("media-cancel")}
  });
  const up=(e:PointerEvent)=>{
    if(!pressed||e.pointerId!==pointer)return;
    pressed=false;
    if(hold){clearTimeout(hold);hold=0;if(e.type==="pointerup")send("media-record")}
    else send(e.type==="pointerup"?"media-finish":"media-cancel");
  };
  document.addEventListener("pointerup",up,true);
  document.addEventListener("pointercancel",up,true);
  document.addEventListener("lostpointercapture",up,true);
  document.addEventListener("click",e=>{
    if(!(e.target as Element).closest(".media-buttons .mic"))return;
    e.preventDefault();e.stopImmediatePropagation();
    if(!e.detail){
      if(locked)send("media-finish");
      else {locked=true;send("media-start",{...owner(),token:++token})}
    }
  },true);
  addEventListener("keydown",e=>{
    if(e.key==="Escape"&&(recording||pressed)){e.stopImmediatePropagation();send("media-cancel")}
    if(el(".viewer")&&!(e.target instanceof HTMLVideoElement)&&["ArrowLeft","ArrowRight"].includes(e.key)){
      e.preventDefault();step(e.key==="ArrowRight");
    }
  },true);
}
