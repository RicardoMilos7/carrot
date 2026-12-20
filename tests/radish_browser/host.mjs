// Direct host lifecycle tests using a fake scalar guest on a real browser DOM.
import {mountRadish} from "./packages/radish/browser/host.mjs";
const enc=new TextEncoder(), dec=new TextDecoder();
let events=[], closed=false, width,height,dirty=true;
const packet=()=>{
  const bytes=new Uint8Array(16+4*width*height); const v=new DataView(bytes.buffer);
  [width,height,0,height].forEach((w,i)=>v.setUint32(i*4,w,true));
  for(let i=16;i<bytes.length;i+=4) bytes.set([30,60,90,255],i);
  return bytes;
};
let mode="cpu", errors=[];
const fixture={instantiate: async (_,opts)=>({
  run(){return 0},
  callExport(n,...p){
    if(n==="radish_web_start"||n==="radish_web_resize"){ width=Math.round(p[0]*p[2]);height=Math.round(p[1]*p[2]);dirty=true;return 0; }
    if(n==="radish_web_stop") { closed=true;return 0; }
    if(n==="radish_web_event") {
       events.push(p.concat(dec.decode(opts.functions.get("radish.read_event_text")())));
       dirty=true; return p[0]===4 && p[4]>0 ? 1 : 0;
    }
    if(n==="radish_web_frame"){
      if(!dirty) return 0;
      dirty=false;
      opts.functions.get("radish.present_accessibility")(enc.encode(JSON.stringify({
       editing:true, nodes:[{id:1,parent:0,role:"textbox",name:"Draft",value:"draft",enabled:true,canFocus:true,canEdit:true,focused:true,x:0,y:0,width:30,height:30}]
      })));
      if(mode==="gpu") return 2;
      if(mode==="partial") {
        const bytes=packet().slice(0,16+width*4);
        new DataView(bytes.buffer).setUint32(12,1,true);
        opts.functions.get("radish.present_rgba")(bytes);
      } else {
        opts.functions.get("radish.present_rgba")(packet());
      }
      return 1;
    }
  },
  dispose(){}
})};
export async function verify(){
 const canvas=document.createElement("canvas");
 canvas.style.cssText="width:60px;height:40px";
 document.body.append(canvas);
 const outcome=[];
 const instance=await mountRadish({canvas,module:fixture,gpu:{},onRendererChanged:x=>outcome.push(x),onError:e=>errors.push(String(e))});
 const until=async f=>{for(let i=0;i<30;i++){if(f())return;await new Promise(requestAnimationFrame)}throw Error("condition timeout: "+JSON.stringify({events,errors,outcome}))};
 await until(()=>instance.renderer==="canvas2d");
 if(canvas.getContext("2d").getImageData(0,0,1,1).data.join(",")!=="30,60,90,255") throw Error("wrong pixel");
 const textbox=document.querySelector("[role=textbox]");
 if(textbox.getAttribute("aria-label")!=="Draft") throw Error("wrong semantic role");
 const rect=canvas.getBoundingClientRect();
 canvas.dispatchEvent(new PointerEvent("pointerdown",{clientX:rect.left+3,clientY:rect.top+4,button:0,pointerId:1,bubbles:true}));
 const proxy=document.querySelector("[data-radish-ime]");
 if(document.activeElement!==proxy)throw Error("IME not focused");
 proxy.dispatchEvent(new InputEvent("beforeinput",{inputType:"insertText",data:"🥕",cancelable:true,bubbles:true}));
 proxy.dispatchEvent(new CompositionEvent("compositionstart",{bubbles:true}));
 proxy.dispatchEvent(new CompositionEvent("compositionupdate",{bubbles:true,data:"x"}));
 proxy.dispatchEvent(new CompositionEvent("compositionend",{bubbles:true,data:"é"}));
 proxy.dispatchEvent(new InputEvent("beforeinput",{inputType:"insertFromComposition",data:"é",cancelable:true,bubbles:true}));
 if(events.filter(x=>x[0]===7).map(x=>x[5]).join(",")!=="🥕,é")throw Error("wrong input "+JSON.stringify(events));
 for (const [dy,prevented] of [[1.375,true],[-2,false]]) {
    const wheel=new WheelEvent("wheel",{deltaY:dy,cancelable:true});
    canvas.dispatchEvent(wheel);
    if(wheel.defaultPrevented!==prevented || events.at(-1)[4]!==dy*1000)throw Error("wheel ownership");
 }
 mode="gpu";dirty=true;
 await until(()=>instance.renderer==="webgpu");
 if(instance.canvas===canvas||canvas.isConnected)throw Error("GPU canvas not isolated");
 instance.canvas.style.width="73px";
 mode="cpu";dirty=true;
 await until(()=>instance.renderer==="canvas2d");
 if(instance.canvas!==canvas||!canvas.isConnected)throw Error("CPU canvas not restored");
 if(Math.abs(canvas.getBoundingClientRect().width-73)>1)throw Error("fallback lost current layout");
 mode="partial";dirty=true;
 await until(()=>errors.length>0);
 if(!errors[0].includes("incomplete")) throw Error("invalid frame not refused");
 if(!closed||!instance.closed||document.querySelector("[data-radish-ime]"))throw Error("teardown");
 const cancelled = new AbortController();
 let finishLoad;
 let staleGuestRan = false;
 let staleGuestDisposed = false;
 const delayed = mountRadish({
     canvas, renderer:"canvas2d", signal:cancelled.signal,
     module:{instantiate:() => new Promise(resolve => { finishLoad = resolve; })},
 });
 cancelled.abort();
 finishLoad({run(){staleGuestRan = true;}, dispose(){staleGuestDisposed = true;}});
 let rejected = false;
 try { await delayed; } catch (error) { rejected = error.name === "AbortError"; }
 if (!rejected || staleGuestRan || !staleGuestDisposed) throw Error("cancelled mount leaked a late guest");
 return "Radish browser host lifecycle passed";
}
