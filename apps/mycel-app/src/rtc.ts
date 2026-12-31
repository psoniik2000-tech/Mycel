import {CallMedia,Peer,loadVoice,saveVoice,ring,Mic,speakers,micError,Voice} from "./call";
let media:CallMedia|undefined, peers:Peer[]=[], stopRing:(()=>void)|undefined;
let stopTest:(()=>void)|undefined;
export function rtcPatched(){
  const local=document.querySelector<HTMLVideoElement>("#local-camera");
  if(local&&media&&local.srcObject!==media.local) local.srcObject=media.local;
  for(const p of peers){
    const box=document.getElementById("video-"+p.id);
    if(box&&box.firstChild!==p.canvas) box.replaceChildren(p.canvas);
  }
  if(!document.getElementById("voice-form")) stopTest?.();
}
export function rtcEffect(name:string,d:any){
  switch(name){
    case "ring":
      stopRing?.(); stopRing=d.kind?ring(d.kind,undefined,msg=>{if(msg)notify("toast",{text:msg})}):undefined;break;
    case "stop":media?.stop();media=undefined;peers=[];break;
    case "bind":media?.bind(d.id);break;
    case "present":media?.setParticipants(d.on);break;
    case "drop":media?.drop(d.id);break;
    case "snapshot":{
      const t=Date.now();
      return JSON.stringify(media?{mic:media.mic,cam:media.cam,screen:media.screen,weak:media.weak(),micErr:media.micErr,outErr:media.outErr,
        talking:media.mic&&media.level()>loadVoice().threshold,
        peers:peers.map(p=>({id:p.id,account:p.account(),net:p.net(),error:p.audioErr(),talk:t-p.talkAt<450,video:t-p.videoAt<2800}))}:{});
    }
  }
  return "";
}
let notify:(event:string,data?:any)=>void;
export function initRTC(fn:typeof notify){
  notify=fn;
  navigator.mediaDevices?.addEventListener("devicechange",()=>{if(document.getElementById("voice-form"))notify("voice-refresh")});
}
function values(d:any):Voice{
  const v=loadVoice();
  for(const k of Object.keys(v) as (keyof Voice)[]){
    if(d[k]!==undefined) Object.assign(v,{[k]:typeof v[k]==="number"?Number(d[k]):d[k]});
  }
  return v;
}
export async function rtcRequest(cmd:string,d:any){
  switch(cmd){
    case "$rtc-start":{
      media?.stop(); peers=[];
      const m=media=new CallMedia(p=>{if(m===media)peers=p});
      try{await m.start(d.video,d.space)}catch(e){m.stop();if(m===media)media=undefined;throw e}
      if(m!==media){m.stop();throw Error("Звонок завершён")}
      if(m.camErr)notify("toast",{text:m.camErr});
      break;
    }
    case "$rtc-mic":media?.setMic(!media.mic);break;
    case "$rtc-retry":media?.retryMic();break;
    case "$rtc-cam":await media?.setCam(!media.cam);break;
    case "$rtc-screen":await media?.setScreen(!media.screen);break;
    case "$rtc-flip":await media?.flipCam();break;
    case "$rtc-devices":{
      const devices=(await navigator.mediaDevices.enumerateDevices()).map(({deviceId,kind,label})=>({id:deviceId,kind,label})).filter(x=>x.id);
      return {devices,v:values(d),sink:"setSinkId" in HTMLMediaElement.prototype||"setSinkId" in AudioContext.prototype};
    }
    case "$rtc-save":{
      stopTest?.();
      const v=values(d);saveVoice(v);await media?.apply(v);break;
    }
    case "$rtc-test":{
      if(stopTest){stopTest();return}
      const ctx=new AudioContext({sampleRate:48000}), v=values(d),mic=new Mic(ctx),output=speakers(ctx,v,msg=>{if(msg)notify("toast",{text:msg})});
      let timer=0;
      const close=stopTest=()=>{clearInterval(timer);mic.close();output.close();void ctx.close();if(stopTest===close) stopTest=undefined;
        const meter=document.querySelector<HTMLMeterElement>("#voice-meter");if(meter)meter.value=-100};
      try{
        await ctx.resume();await mic.open(v);if(stopTest!==close)return;
        mic.gain.connect(output);
        timer=window.setInterval(()=>{const meter=document.querySelector<HTMLMeterElement>("#voice-meter");if(meter)meter.value=mic.level();else close()},100);
        mic.onLost=()=>{close();notify("toast",{text:"Микрофон отключён"})};
        notify("voice-refresh",d);
      }catch(e){close();throw Error(micError(e))}
      break;
    }
  }
}
